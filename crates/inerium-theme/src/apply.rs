//! Atomic application of themes across desktop environments and applications.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::emit::*;
use crate::loader::{config_root, get_home};
use crate::model::ThemeConfig;

pub fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    let resolved = if let Ok(canon) = path.canonicalize() {
        canon
    } else {
        let mut curr = path.to_path_buf();
        let mut depth = 0;
        while curr.is_symlink() && depth < 16 {
            depth += 1;
            match fs::read_link(&curr) {
                Ok(target) => {
                    curr = if target.is_relative() {
                        curr.parent().map(|p| p.join(&target)).unwrap_or(target)
                    } else {
                        target
                    };
                    if let Ok(canon) = curr.canonicalize() {
                        curr = canon;
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        curr
    };
    let path = &resolved;

    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("inerium");
    let tmp_name = format!(".{filename}.tmp.{pid}.{nanos}.{seq}");
    let tmp_path = path.with_file_name(tmp_name);

    let res = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

pub fn atomic_write_nofollow(path: &Path, content: &str, mode: u32) -> std::io::Result<()> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
    })?;
    fs::create_dir_all(parent)?;

    let parent_meta = fs::symlink_metadata(parent)?;
    if parent_meta.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "parent directory is a symlink",
        ));
    }
    let my_uid = fs::metadata("/proc/self")?.uid();
    let parent_uid = parent_meta.uid();
    if parent_uid != my_uid && parent_uid != 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "parent directory owned by untrusted uid",
        ));
    }

    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target path is a symlink",
        ));
    }

    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let filename = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("inerium");
    let tmp_path = path.with_file_name(format!(".{filename}.tmp.{pid}.{nanos}.{seq}"));

    let res = (|| -> std::io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "riscv64")))]
        {
            const O_NOFOLLOW: i32 = 0x20000;
            opts.custom_flags(O_NOFOLLOW);
        }
        #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
        {
            const O_NOFOLLOW: i32 = 0x8000;
            opts.custom_flags(O_NOFOLLOW);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;

        if let Ok(meta) = fs::symlink_metadata(path)
            && meta.file_type().is_symlink()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "target path became a symlink",
            ));
        }

        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    res
}

fn sanitize_ini_value(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect()
}

pub fn icon_theme_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = get_home();

    if let Some(xdg_data_home) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(xdg_data_home).join("icons"));
    } else {
        dirs.push(home.join(".local/share/icons"));
    }

    dirs.push(home.join(".icons"));

    let mut xdg_dirs = Vec::new();
    if let Ok(raw) = std::env::var("XDG_DATA_DIRS") {
        for segment in raw.split(':').map(str::trim).filter(|s| !s.is_empty()) {
            xdg_dirs.push(PathBuf::from(segment).join("icons"));
        }
    }

    if xdg_dirs.is_empty() {
        dirs.push(PathBuf::from("/usr/local/share/icons"));
        dirs.push(PathBuf::from("/usr/share/icons"));
    } else {
        dirs.extend(xdg_dirs);
    }

    dirs
}

pub fn resolve_icon_theme_in(is_dark: bool, search_dirs: &[PathBuf]) -> &'static str {
    let preferred = if is_dark { "Colloid-Dark" } else { "Colloid-Light" };
    let fallback = if is_dark { "Papirus-Dark" } else { "Papirus-Light" };

    if search_dirs
        .iter()
        .any(|dir| dir.join(preferred).join("index.theme").is_file())
    {
        preferred
    } else {
        fallback
    }
}

fn format_font_size(size: f32) -> String {
    if (size - size.round()).abs() < 0.01 {
        format!("{}", size.round() as i32)
    } else {
        format!("{size:.1}")
    }
}

pub fn update_qtct_conf_content(
    content: &str,
    color_path: &str,
    icon_theme: &str,
    fonts: Option<(&str, &str, f32)>,
) -> String {
    let mut lines = Vec::new();
    let mut in_appearance = false;
    let mut has_color_path = false;
    let mut has_icon_theme = false;
    let mut in_fonts = false;
    let mut has_fonts_section = false;
    let mut has_general_font = false;
    let mut has_fixed_font = false;

    let target_color_path = format!("color_scheme_path={}", sanitize_ini_value(color_path));
    let target_icon_theme = format!("icon_theme={}", sanitize_ini_value(icon_theme));
    let target_fonts = fonts.map(|(ui_font, mono_font, size)| {
        let size_str = format_font_size(size);
        (
            format!(
                "general=\"{},{},-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\"",
                sanitize_ini_value(ui_font),
                size_str
            ),
            format!(
                "fixed=\"{},{},-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\"",
                sanitize_ini_value(mono_font),
                size_str
            ),
        )
    });

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "[Appearance]" {
            in_appearance = true;
            in_fonts = false;
            lines.push(line.to_string());
            continue;
        }
        if trimmed == "[Fonts]" {
            if in_appearance {
                if !has_color_path {
                    lines.push(target_color_path.clone());
                    has_color_path = true;
                }
                if !has_icon_theme {
                    lines.push(target_icon_theme.clone());
                    has_icon_theme = true;
                }
                in_appearance = false;
            }
            in_fonts = true;
            has_fonts_section = true;
            lines.push(line.to_string());
            continue;
        }
        if trimmed.starts_with('[') {
            if in_appearance {
                if !has_color_path {
                    lines.push(target_color_path.clone());
                    has_color_path = true;
                }
                if !has_icon_theme {
                    lines.push(target_icon_theme.clone());
                    has_icon_theme = true;
                }
                in_appearance = false;
            }
            if in_fonts {
                if let Some((ref general_line, ref fixed_line)) = target_fonts {
                    if !has_general_font {
                        lines.push(general_line.clone());
                        has_general_font = true;
                    }
                    if !has_fixed_font {
                        lines.push(fixed_line.clone());
                        has_fixed_font = true;
                    }
                }
                in_fonts = false;
            }
        }

        if in_appearance {
            if trimmed.starts_with("color_scheme_path=") {
                lines.push(target_color_path.clone());
                has_color_path = true;
                continue;
            }
            if trimmed.starts_with("icon_theme=") {
                lines.push(target_icon_theme.clone());
                has_icon_theme = true;
                continue;
            }
        }
        if in_fonts && let Some((ref general_line, ref fixed_line)) = target_fonts {
            if trimmed.starts_with("general=") {
                lines.push(general_line.clone());
                has_general_font = true;
                continue;
            }
            if trimmed.starts_with("fixed=") {
                lines.push(fixed_line.clone());
                has_fixed_font = true;
                continue;
            }
        }
        lines.push(line.to_string());
    }

    if in_appearance {
        if !has_color_path {
            lines.push(target_color_path);
        }
        if !has_icon_theme {
            lines.push(target_icon_theme);
        }
    }
    if in_fonts && let Some((ref general_line, ref fixed_line)) = target_fonts {
        if !has_general_font {
            lines.push(general_line.clone());
        }
        if !has_fixed_font {
            lines.push(fixed_line.clone());
        }
    }
    if !has_fonts_section && let Some((general_line, fixed_line)) = target_fonts {
        lines.push(String::new());
        lines.push("[Fonts]".to_string());
        lines.push(general_line);
        lines.push(fixed_line);
    }

    lines.join("\n") + "\n"
}

pub fn update_kdeglobals(
    path: &Path,
    scheme_name: &str,
    theme_name: &str,
    icon_theme: &str,
    kde_colors: &str,
    ui_font: Option<(&str, f32)>,
) {
    let scheme_name = sanitize_ini_value(scheme_name);
    let theme_name = sanitize_ini_value(theme_name);
    let icon_theme = sanitize_ini_value(icon_theme);
    let existing = fs::read_to_string(path).unwrap_or_default();
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current_sec_name = String::new();
    let mut current_lines = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("# Generated by inerium-theme") {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if !current_sec_name.is_empty() || !current_lines.is_empty() {
                while current_lines.last().map(|l: &String| l.trim().is_empty()).unwrap_or(false) {
                    current_lines.pop();
                }
                sections.push((current_sec_name, current_lines));
            }
            current_sec_name = trimmed.to_string();
            current_lines = Vec::new();
        } else {
            current_lines.push(line.to_string());
        }
    }
    if !current_sec_name.is_empty() || !current_lines.is_empty() {
        while current_lines.last().map(|l: &String| l.trim().is_empty()).unwrap_or(false) {
            current_lines.pop();
        }
        sections.push((current_sec_name, current_lines));
    }

    sections.retain(|(name, _)| {
        !name.starts_with("[Colors:") && !name.starts_with("[ColorEffects:")
    });

    let general_idx = sections.iter().position(|(name, _)| name == "[General]");
    let font_line = ui_font.map(|(f, sz)| {
        format!(
            "font={},{},-1,5,50,0,0,0,0,0",
            sanitize_ini_value(f),
            format_font_size(sz)
        )
    });
    if let Some(idx) = general_idx {
        let lines = &mut sections[idx].1;
        let mut cs_found = false;
        let mut name_found = false;
        let mut font_found = false;
        for line in lines.iter_mut() {
            if line.starts_with("ColorScheme=") {
                *line = format!("ColorScheme={}", scheme_name);
                cs_found = true;
            } else if line.starts_with("Name=") {
                *line = format!("Name={}", theme_name);
                name_found = true;
            } else if let Some(ref fl) = font_line
                && line.starts_with("font=")
            {
                *line = fl.clone();
                font_found = true;
            }
        }
        if !cs_found {
            lines.push(format!("ColorScheme={}", scheme_name));
        }
        if !name_found {
            lines.push(format!("Name={}", theme_name));
        }
        if let Some(fl) = font_line
            && !font_found
        {
            lines.push(fl);
        }
    } else {
        let mut general_lines = vec![
            format!("ColorScheme={}", scheme_name),
            format!("Name={}", theme_name),
            "TerminalApplication=kitty".to_string(),
        ];
        if let Some(fl) = font_line {
            general_lines.push(fl);
        }
        sections.insert(0, ("[General]".to_string(), general_lines));
    }

    let icons_idx = sections.iter().position(|(name, _)| name == "[Icons]");
    if let Some(idx) = icons_idx {
        let lines = &mut sections[idx].1;
        let mut theme_found = false;
        for line in lines.iter_mut() {
            if line.starts_with("Theme=") {
                *line = format!("Theme={}", icon_theme);
                theme_found = true;
            }
        }
        if !theme_found {
            lines.push(format!("Theme={}", icon_theme));
        }
    } else {
        sections.push((
            "[Icons]".to_string(),
            vec![format!("Theme={}", icon_theme)],
        ));
    }

    if !sections.iter().any(|(name, _)| name == "[KDE]") {
        sections.push((
            "[KDE]".to_string(),
            vec!["contrast=4".to_string(), "widgetStyle=Fusion".to_string()],
        ));
    }

    let mut out = String::new();
    for (sec, mut lines) in sections {
        while lines.last().map(|l: &String| l.trim().is_empty()).unwrap_or(false) {
            lines.pop();
        }
        if sec.is_empty() && lines.is_empty() {
            continue;
        }
        if !sec.is_empty() {
            out.push_str(&sec);
            out.push('\n');
        }
        for l in lines {
            out.push_str(&l);
            out.push('\n');
        }
        out.push('\n');
    }

    let mut in_skip = false;
    for line in kde_colors.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("# Generated by inerium-theme") {
            continue;
        }
        if trimmed == "[General]" {
            in_skip = true;
            continue;
        }
        if in_skip && trimmed.starts_with('[') {
            in_skip = false;
        }
        if !in_skip {
            out.push_str(line);
            out.push('\n');
        }
    }

    while out.ends_with("\n\n") {
        out.pop();
    }
    out.push('\n');

    let _ = atomic_write(path, out.trim_start());
}

pub fn run_theme_hooks(theme: &ThemeConfig) {
    let hooks_dir = config_root().join("inerium/hooks.d");
    if let Ok(entries) = fs::read_dir(&hooks_dir) {
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            if path.is_file() {
                // Ignore backup/disabled files and markdown
                if let Some(ext) = path.extension().and_then(|x| x.to_str())
                    && matches!(ext, "bak" | "old" | "disabled" | "md" | "txt")
                {
                    continue;
                }
                if let Some(name) = path.file_name().and_then(|n| n.to_str())
                    && (name.starts_with('.') || name.ends_with('~'))
                {
                    continue;
                }
                // Check executable bit (owner, group, or other)
                if let Ok(meta) = fs::metadata(&path)
                    && meta.permissions().mode() & 0o111 == 0
                {
                    continue;
                }
                if let Ok(mut child) = Command::new(&path)
                    .args([
                        &theme.theme.variant,
                        &theme.theme.id,
                        &theme.theme.name,
                        &theme.theme.author,
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
            }
        }
    }
}

fn update_dolphinrc_content(content: &str, kde_scheme_name: &str) -> String {
    let mut lines = Vec::new();
    let mut has_ui = false;
    let mut in_ui = false;
    let mut color_written = false;
    for line in content.lines() {
        if line.trim() == "[UiSettings]" {
            in_ui = true;
            has_ui = true;
            lines.push(line.to_string());
            continue;
        }
        if in_ui && line.starts_with('[') {
            if !color_written {
                lines.push(format!("ColorScheme={}", kde_scheme_name));
                color_written = true;
            }
            in_ui = false;
        }
        if in_ui && line.starts_with("ColorScheme=") {
            lines.push(format!("ColorScheme={}", kde_scheme_name));
            color_written = true;
            continue;
        }
        lines.push(line.to_string());
    }
    if !has_ui {
        lines.push("[UiSettings]".to_string());
        lines.push(format!("ColorScheme={}", kde_scheme_name));
    } else if in_ui && !color_written {
        lines.push(format!("ColorScheme={}", kde_scheme_name));
    }
    lines.join("\n") + "\n"
}

fn get_runtime_dir() -> PathBuf {
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(rt)
    } else {
        #[cfg(unix)]
        let uid = unsafe {
            unsafe extern "C" {
                fn getuid() -> u32;
            }
            getuid()
        };
        #[cfg(not(unix))]
        let uid = 1000;
        PathBuf::from(format!("/run/user/{}", uid))
    }
}

pub fn apply_theme_with_overrides(theme: &ThemeConfig) {
    let appearance = crate::appearance::load_appearance_config();
    let effective = crate::appearance::apply_appearance_overrides(theme, &appearance);
    apply_theme_raw(effective.as_ref());
}

pub fn apply_theme(theme: &ThemeConfig) {
    apply_theme_with_overrides(theme);
}

pub fn apply_theme_raw(theme: &ThemeConfig) {
    let home = get_home();
    let cfg_root = config_root();
    let is_dark = theme.theme.variant == "dark";
    let safe_id: String = theme
        .theme
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let safe_id = if safe_id.is_empty() {
        "custom".to_string()
    } else {
        safe_id
    };
    let kde_scheme_name = format!("Inerium-{}", safe_id);

    // 0. Ensure target directories exist
    let inerium_cfg_dir = cfg_root.join("inerium");
    let _ = fs::create_dir_all(&inerium_cfg_dir);
    let _ = fs::create_dir_all(inerium_cfg_dir.join("hooks.d"));
    let _ = fs::create_dir_all(crate::appearance::generated_dir());
    let _ = fs::create_dir_all(cfg_root.join("hypr/config"));
    let _ = fs::create_dir_all(cfg_root.join("kitty/themes"));
    let _ = fs::create_dir_all(home.join(".local/share/color-schemes"));

    // 1. Write metadata current.json & theme-vars.css
    let current_json = inerium_cfg_dir.join("current.json");
    if let Ok(json_str) = serde_json::to_string_pretty(&theme.theme) {
        let _ = atomic_write(&current_json, &(json_str + "\n"));
    }

    let theme_vars_css = crate::appearance::theme_vars_css_path();
    let _ = atomic_write(&theme_vars_css, &emit_gtk_vars(theme));

    // 2. GSettings (Portal, Browsers, VS Code, GTK)
    let (gsettings_scheme, gtk_theme, icon_theme) = if is_dark {
        ("prefer-dark", "adw-gtk3-dark", "Papirus-Dark")
    } else {
        ("prefer-light", "adw-gtk3", "Papirus-Light")
    };

    let _ = Command::new("gsettings")
        .args(["set", "org.gnome.desktop.interface", "color-scheme", gsettings_scheme])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("gsettings")
        .args(["set", "org.gnome.desktop.interface", "gtk-theme", gtk_theme])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("gsettings")
        .args(["set", "org.gnome.desktop.interface", "icon-theme", icon_theme])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    // 2b. Typography (GSettings and GTK settings.ini)
    if let Some(typo) = &theme.typography {
        let font_ui_str = format!("{} {}", typo.get_ui_font(), typo.get_size());
        let font_mono_str = format!("{} {}", typo.get_mono_font(), typo.get_size());
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.interface", "font-name", &font_ui_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.interface", "document-font-name", &font_ui_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.interface", "monospace-font-name", &font_mono_str])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    // 3. GTK 3 & GTK 4 settings.ini and Libadwaita CSS
    let prefer_dark_str = if is_dark { "1" } else { "0" };
    let libadwaita_css = emit_libadwaita_css(theme);
    let font_spec = theme.typography.as_ref().map(|t| format!("{} {}", t.get_ui_font(), t.get_size()));
    for gtk_ver in &["gtk-3.0", "gtk-4.0"] {
        let dir = cfg_root.join(gtk_ver);
        let _ = fs::create_dir_all(&dir);
        let _ = atomic_write(&dir.join("gtk.css"), &libadwaita_css);

        let path = dir.join("settings.ini");
        if let Ok(content) = fs::read_to_string(&path) {
            let mut lines = Vec::new();
            let mut font_written = false;
            for line in content.lines() {
                if line.starts_with("gtk-theme-name=") {
                    lines.push(format!("gtk-theme-name={}", gtk_theme));
                } else if line.starts_with("gtk-application-prefer-dark-theme=") {
                    lines.push(format!("gtk-application-prefer-dark-theme={}", prefer_dark_str));
                } else if line.starts_with("gtk-icon-theme-name=") {
                    lines.push(format!("gtk-icon-theme-name={}", icon_theme));
                } else if line.starts_with("gtk-font-name=") {
                    if let Some(ref f) = font_spec {
                        lines.push(format!("gtk-font-name={}", f));
                        font_written = true;
                    } else {
                        lines.push(line.to_string());
                    }
                } else {
                    lines.push(line.to_string());
                }
            }
            if !font_written && let Some(ref f) = font_spec {
                lines.push(format!("gtk-font-name={}", f));
            }
            let _ = atomic_write(&path, &(lines.join("\n") + "\n"));
        }
    }

    // 3b. XDG Desktop Portal GTK (refresh CSS cache for file/app choosers)
    let _ = Command::new("systemctl")
        .args(["--user", "try-restart", "--no-block", "xdg-desktop-portal-gtk"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    // 4. KDE / Dolphin / Qt
    let kde_colors_content = emit_kde_colors(theme);
    let kde_colors_path = home.join(format!(".local/share/color-schemes/{}.colors", kde_scheme_name));
    let _ = atomic_write(&kde_colors_path, &kde_colors_content);

    let kde_qt_icon_theme = resolve_icon_theme_in(is_dark, &icon_theme_search_dirs());
    let kdeglobals_path = cfg_root.join("kdeglobals");
    let typo_fonts = theme
        .typography
        .as_ref()
        .map(|t| (t.get_ui_font(), t.get_mono_font(), t.font_size.unwrap_or(11.0)));
    update_kdeglobals(
        &kdeglobals_path,
        &kde_scheme_name,
        &theme.theme.name,
        kde_qt_icon_theme,
        &kde_colors_content,
        typo_fonts.map(|(ui, _, sz)| (ui, sz)),
    );

    let dolphinrc_path = cfg_root.join("dolphinrc");
    if let Ok(content) = fs::read_to_string(&dolphinrc_path) {
        let updated = update_dolphinrc_content(&content, &kde_scheme_name);
        let _ = atomic_write(&dolphinrc_path, &updated);
    }

    let _ = Command::new("plasma-apply-colorscheme")
        .arg(&kde_scheme_name)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    // 4b. Qt5ct & Qt6ct
    let qtct_content = emit_qtct_colors(theme);
    for (dir_name, icon_theme) in [
        ("qt5ct", if is_dark { "Papirus-Dark" } else { "Papirus-Light" }),
        ("qt6ct", kde_qt_icon_theme),
    ] {
        let colors_dir = cfg_root.join(format!("{}/colors", dir_name));
        let _ = fs::create_dir_all(&colors_dir);
        let color_conf = colors_dir.join("Inerium-Current.conf");
        let _ = atomic_write(&color_conf, &qtct_content);

        let conf_path = cfg_root.join(format!("{}/{}.conf", dir_name, dir_name));
        if let Ok(content) = fs::read_to_string(&conf_path) {
            let updated = update_qtct_conf_content(
                &content,
                &color_conf.display().to_string(),
                icon_theme,
                typo_fonts,
            );
            let _ = atomic_write(&conf_path, &updated);
        }
    }

    // 7. Kitty
    let kitty_theme = cfg_root.join("kitty/themes/current-theme.conf");
    let _ = atomic_write(&kitty_theme, &emit_kitty_conf(theme));
    let _ = Command::new("pkill")
        .args(["-SIGUSR1", "-x", "kitty"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    // 9. Hyprland
    let hypr_colors = crate::appearance::hypr_colors_lua_path();
    let _ = atomic_write(&hypr_colors, &emit_hyprland_lua(theme));
    let _ = Command::new("hyprctl")
        .arg("reload")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    // 11. Hyprlock & Greeter
    let hyprlock_colors = cfg_root.join("hypr/hyprlock-colors.conf");
    let _ = atomic_write(&hyprlock_colors, &emit_hyprlock_conf(theme));

    let greeter_css = emit_greeter_css(theme);
    let greeter_targets = [
        PathBuf::from("/var/cache/inerium/greeter-theme.css"),
        PathBuf::from("/var/tmp/inerium/greeter-theme.css"),
    ];
    for t in &greeter_targets {
        if let Err(e) = atomic_write_nofollow(t, &greeter_css, 0o644)
            && e.kind() == std::io::ErrorKind::PermissionDenied
        {
            eprintln!(
                "[inerium-theme] warning: cannot write {} ({}). If using inerium-greeter, ensure your user is in group 'greeter' (run: sudo inerium greeter enable).",
                t.display(),
                e
            );
        }
    }

    // 11. Custom User & App Hooks (~/.config/inerium/hooks.d/*)
    run_theme_hooks(theme);

    // 12. Inerium Shell Daemon Hot-Reload via UNIX domain socket
    let sock_path = get_runtime_dir().join("inerium-popups.sock");
    if let Ok(mut stream) = UnixStream::connect(&sock_path) {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
        let msg = format!("theme {}\n", theme.theme.variant);
        let _ = stream.write_all(msg.as_bytes());
    }

    let bar_sock_path = get_runtime_dir().join("inerium-bar.sock");
    if let Ok(mut stream) = UnixStream::connect(&bar_sock_path) {
        let timeout = Some(std::time::Duration::from_millis(300));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);
        if stream.write_all(b"reload-theme\n").is_ok() {
            let mut buf = [0u8; 16];
            let _ = std::io::Read::read(&mut stream, &mut buf);
        }
    }

    let notifyd_sock_path = get_runtime_dir().join("inerium-notifyd.sock");
    if let Ok(mut stream) = UnixStream::connect(&notifyd_sock_path) {
        let timeout = Some(std::time::Duration::from_millis(300));
        let _ = stream.set_read_timeout(timeout);
        let _ = stream.set_write_timeout(timeout);
        if stream.write_all(b"reload-theme\n").is_ok() {
            let mut buf = [0u8; 64];
            let _ = std::io::Read::read(&mut stream, &mut buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_update_kdeglobals_idempotent() {
        let temp_dir = std::env::temp_dir().join(format!("test_kdeglobals_{}", std::process::id()));
        let _ = fs::create_dir_all(&temp_dir);
        let kdeglobals_path = temp_dir.join("kdeglobals");

        let initial_content = r#"
[General]
ColorScheme=OldTheme
Name=OldName
TerminalApplication=kitty

[Icons]
Theme=Papirus-Dark

[KDE]
contrast=4
widgetStyle=Fusion

# Generated by inerium-theme for OldName (author: old)

[ColorEffects:Disabled]
Color=56,56,56
"#;
        fs::write(&kdeglobals_path, initial_content).unwrap();

        let kde_colors = r#"# Generated by inerium-theme for TestTheme (author: test)
[ColorEffects:Disabled]
Color=56,56,56
ColorAmount=0

[Colors:Button]
BackgroundNormal=34,31,31
"#;

        update_kdeglobals(&kdeglobals_path, "Inerium-Test", "TestTheme", "Colloid-Dark", kde_colors, None);
        let first_run = fs::read_to_string(&kdeglobals_path).unwrap();

        update_kdeglobals(&kdeglobals_path, "Inerium-Test", "TestTheme", "Colloid-Dark", kde_colors, None);
        let second_run = fs::read_to_string(&kdeglobals_path).unwrap();

        let _ = fs::remove_dir_all(&temp_dir);

        assert_eq!(first_run, second_run);
        assert!(!first_run.contains("OldTheme"));
        assert!(!first_run.contains("OldName"));
        assert_eq!(first_run.matches("# Generated by inerium-theme").count(), 0);
        assert!(first_run.contains("ColorScheme=Inerium-Test"));
        assert!(first_run.contains("Name=TestTheme"));
        assert!(first_run.contains("Theme=Colloid-Dark"));
    }

    #[test]
    fn test_update_dolphinrc_inserts_missing_color_scheme_in_ui_settings() {
        let input = "[General]\nVersion=200\n\n[UiSettings]\nMenuBar=Disabled\n\n[MainWindow]\nHeight 1080=900\n";
        let out = update_dolphinrc_content(input, "Inerium-kanagawa-dragon");
        assert!(out.contains("ColorScheme=Inerium-kanagawa-dragon\n[MainWindow]"));

        let eof_input = "[UiSettings]\nMenuBar=Disabled\n";
        let eof_out = update_dolphinrc_content(eof_input, "Inerium-kanagawa-dragon");
        assert_eq!(
            eof_out,
            "[UiSettings]\nMenuBar=Disabled\nColorScheme=Inerium-kanagawa-dragon\n"
        );
    }

    #[test]
    fn test_is_valid_theme_id_rejects_traversal() {
        assert!(crate::loader::is_valid_theme_id("kanagawa-dragon_1"));
        assert!(!crate::loader::is_valid_theme_id(""));
        assert!(!crate::loader::is_valid_theme_id("../evil"));
        assert!(!crate::loader::is_valid_theme_id("a/b"));
        assert!(!crate::loader::is_valid_theme_id("a\\b"));
        assert!(!crate::loader::is_valid_theme_id("a..b"));
    }

    #[test]
    fn test_atomic_write_nofollow_rejects_symlink_and_updates_regular_file() {
        let temp_dir = std::env::temp_dir().join(format!("test_nofollow_{}", std::process::id()));
        let _ = fs::remove_dir_all(&temp_dir);
        fs::create_dir_all(&temp_dir).unwrap();

        let target = temp_dir.join("greeter-theme.css");
        fs::write(&target, "old").unwrap();
        atomic_write_nofollow(&target, "new", 0o644).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");

        let link = temp_dir.join("link-theme.css");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = atomic_write_nofollow(&link, "hacked", 0o644);
        assert!(err.is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_resolve_icon_theme_in() {
        static TEST_ICON_NONCE: AtomicU64 = AtomicU64::new(0);
        let nonce = TEST_ICON_NONCE.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("inerium-icon-theme-test-{nonce}"));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let dirs = vec![root.clone()];
        assert_eq!(resolve_icon_theme_in(true, &dirs), "Papirus-Dark");
        assert_eq!(resolve_icon_theme_in(false, &dirs), "Papirus-Light");

        let dark_dir = root.join("Colloid-Dark");
        fs::create_dir_all(&dark_dir).unwrap();
        fs::write(dark_dir.join("index.theme"), "[Icon Theme]\n").unwrap();
        assert_eq!(resolve_icon_theme_in(true, &dirs), "Colloid-Dark");
        assert_eq!(resolve_icon_theme_in(false, &dirs), "Papirus-Light");

        let light_dir = root.join("Colloid-Light");
        fs::create_dir_all(&light_dir).unwrap();
        fs::write(light_dir.join("index.theme"), "[Icon Theme]\n").unwrap();
        assert_eq!(resolve_icon_theme_in(false, &dirs), "Colloid-Light");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_update_qtct_conf_content_updates_existing_and_adds_missing_fonts() {
        let existing_fonts = "\
[Appearance]
color_scheme_path=/old/path.conf
icon_theme=OldIcons

[Fonts]
fixed=\"OldMono,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\"
general=\"OldSans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\"
";
        let updated = update_qtct_conf_content(
            existing_fonts,
            "/new/path.conf",
            "Colloid-Dark",
            Some(("Inter", "JetBrainsMono Nerd Font", 11.5)),
        );
        assert!(updated.contains("color_scheme_path=/new/path.conf"));
        assert!(updated.contains("icon_theme=Colloid-Dark"));
        assert!(updated.contains("general=\"Inter,11.5,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\""));
        assert!(updated.contains("fixed=\"JetBrainsMono Nerd Font,11.5,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\""));

        let without_fonts = "[Appearance]\nstyle=kvantum\n";
        let added = update_qtct_conf_content(
            without_fonts,
            "/new/path.conf",
            "Papirus-Dark",
            Some(("Cantarell", "Fira Code", 11.0)),
        );
        assert!(added.contains("[Fonts]\n"));
        assert!(added.contains("general=\"Cantarell,11,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\""));
        assert!(added.contains("fixed=\"Fira Code,11,-1,5,400,0,0,0,0,0,0,0,0,0,0,1,,0,0\""));
    }

    #[test]
    fn test_update_kdeglobals_updates_font_in_general() {
        let temp_dir = std::env::temp_dir().join(format!(
            "inerium-theme-kde-font-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&temp_dir);
        let kdeglobals_path = temp_dir.join("kdeglobals");
        fs::write(&kdeglobals_path, "[General]\nName=Old\nfont=OldFont,10,-1,5,50,0,0,0,0,0\n").unwrap();

        update_kdeglobals(
            &kdeglobals_path,
            "Inerium-Test",
            "TestTheme",
            "Colloid-Dark",
            "[Colors:View]\nBackgroundNormal=34,31,31\n",
            Some(("Inter", 11.0)),
        );
        let out = fs::read_to_string(&kdeglobals_path).unwrap();
        assert!(out.contains("font=Inter,11,-1,5,50,0,0,0,0,0"));
        assert!(!out.contains("OldFont"));

        let _ = fs::remove_dir_all(&temp_dir);
    }
}
