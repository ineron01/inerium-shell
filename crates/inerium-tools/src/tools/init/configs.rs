//! Config & asset deployment for `inerium init` (3-zone ownership model).

use std::fs;
use std::path::Path;

fn copy_if_missing(src: &Path, dst: &Path, dry_run: bool) -> Result<bool, String> {
    if dst.exists() || dst.is_symlink() {
        if dry_run {
            println!("[SKIP existing] {}", dst.display());
        }
        return Ok(false);
    }
    if dry_run {
        println!("[CREATE] {} -> {}", src.display(), dst.display());
        return Ok(true);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    fs::copy(src, dst).map_err(|e| format!("copy {} -> {}: {e}", src.display(), dst.display()))?;
    Ok(true)
}

fn render_template_if_missing(
    tpl: &Path,
    dst: &Path,
    home: &Path,
    dry_run: bool,
) -> Result<(), String> {
    if !tpl.is_file() {
        return Ok(());
    }
    if dst.exists() || dst.is_symlink() {
        if dry_run {
            println!("[SKIP existing] {}", dst.display());
        }
        return Ok(());
    }
    if dry_run {
        println!("[CREATE] {} -> {} (template)", tpl.display(), dst.display());
        return Ok(());
    }
    let raw = fs::read_to_string(tpl).map_err(|e| format!("read {}: {e}", tpl.display()))?;
    let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
    let rendered = raw
        .replace("__HOME__", &home.display().to_string())
        .replace("__USER__", &user);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    fs::write(dst, rendered).map_err(|e| format!("write {}: {e}", dst.display()))?;
    Ok(())
}

/// Zone 1: Synchronizes `~/.config/hypr/inerium/*.lua` from the asset root without `.bak`.
pub fn sync_zone1(root: &Path, cfg_dir: &Path, dry_run: bool) -> Result<usize, String> {
    let src_dir = root.join("config/hypr/inerium");
    if !src_dir.is_dir() {
        return Err(format!("Zone 1 source directory not found: {}", src_dir.display()));
    }
    let dst_dir = cfg_dir.join("hypr/inerium");
    if !dry_run {
        fs::create_dir_all(&dst_dir).map_err(|e| format!("mkdir {}: {e}", dst_dir.display()))?;
    }

    let mut updated = 0usize;
    let entries = fs::read_dir(&src_dir).map_err(|e| format!("read {}: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        if !src.is_file() || src.extension().is_none_or(|e| e != "lua") {
            continue;
        }
        let dst = dst_dir.join(entry.file_name());
        if dst.is_symlink() {
            if dry_run {
                println!("[SKIP symlink] {}", dst.display());
            }
            continue;
        }
        let differs = !dst.exists()
            || fs::read(&src).ok() != fs::read(&dst).ok();
        if differs {
            updated += 1;
            if dry_run {
                println!("[UPDATE Zone 1] {} -> {}", src.display(), dst.display());
            } else {
                fs::copy(&src, &dst)
                    .map_err(|e| format!("copy {} -> {}: {e}", src.display(), dst.display()))?;
            }
        }
    }
    Ok(updated)
}

/// Checks whether any Zone 1 file (`hypr/inerium/*.lua`) is missing or differs from the asset root.
pub fn zone1_needs_sync(root: &Path, cfg_dir: &Path) -> Result<bool, String> {
    let src_dir = root.join("config/hypr/inerium");
    if !src_dir.is_dir() {
        return Err(format!("Zone 1 source directory not found: {}", src_dir.display()));
    }
    let dst_dir = cfg_dir.join("hypr/inerium");
    let entries = fs::read_dir(&src_dir).map_err(|e| format!("read {}: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let src = entry.path();
        if !src.is_file() || src.extension().is_none_or(|e| e != "lua") {
            continue;
        }
        let dst = dst_dir.join(entry.file_name());
        let src_bytes = fs::read(&src).map_err(|e| format!("read {}: {e}", src.display()))?;
        match fs::read(&dst) {
            Ok(dst_bytes) if dst_bytes == src_bytes => {}
            _ => return Ok(true),
        }
    }
    Ok(false)
}

const STATIC_FILES: &[&str] = &[
    "environment.d/10-theme.conf",
    "gtk-3.0/gtk.css",
    "gtk-3.0/settings.ini",
    "gtk-4.0/gtk.css",
    "gtk-4.0/settings.ini",
    "kitty/kitty.conf",
    "mako/config",
    "mako/colors",
    "uwsm/env",
    "uwsm/env-hyprland",
    "btop/btop.conf",
    "fish/config.fish",
    "kdeglobals",
    "dolphinrc",
    "hypr/hyprland.lua",
    "hypr/hyprlock.conf",
    "hypr/hypridle.conf",
    "hypr/xdph.conf",
];

const GLOB_DIRS: &[(&str, &str)] = &[
    ("kitty/themes", "conf"),
    ("rofi", "rasi"),
    ("fish/functions", "fish"),
    ("qt5ct/colors", "conf"),
    ("qt6ct/colors", "conf"),
];

const TEMPLATES: &[(&str, &str)] = &[
    ("qt5ct/qt5ct.conf.template", "qt5ct/qt5ct.conf"),
    ("qt6ct/qt6ct.conf.template", "qt6ct/qt6ct.conf"),
    ("hypr/hyprpaper.conf.template", "hypr/hyprpaper.conf"),
];

pub struct Zone3Result {
    pub input_created: bool,
    pub monitors_created: bool,
}

/// Zone 3: Copies user-owned configs only if the destination file does not exist.
pub fn deploy_zone3_configs(
    root: &Path,
    cfg_dir: &Path,
    home: &Path,
    dry_run: bool,
) -> Result<Zone3Result, String> {
    let cfg_src = root.join("config");

    for rel in STATIC_FILES {
        let src = cfg_src.join(rel);
        if src.is_file() {
            copy_if_missing(&src, &cfg_dir.join(rel), dry_run)?;
        }
    }

    for (rel_dir, ext) in GLOB_DIRS {
        let sdir = cfg_src.join(rel_dir);
        if let Ok(entries) = fs::read_dir(&sdir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && p.extension().is_some_and(|e| e == *ext) {
                    copy_if_missing(&p, &cfg_dir.join(rel_dir).join(entry.file_name()), dry_run)?;
                }
            }
        }
    }

    // Hyprland user config/*.lua
    let mut input_created = false;
    let mut monitors_created = false;
    let hypr_cfg_src = cfg_src.join("hypr/config");
    if let Ok(entries) = fs::read_dir(&hypr_cfg_src) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().is_some_and(|e| e == "lua") {
                let name = entry.file_name();
                let created = copy_if_missing(&p, &cfg_dir.join("hypr/config").join(&name), dry_run)?;
                if name == "input.lua" {
                    input_created = created;
                } else if name == "monitors.lua" {
                    monitors_created = created;
                }
            }
        }
    }

    for (tpl_rel, dst_rel) in TEMPLATES {
        render_template_if_missing(&cfg_src.join(tpl_rel), &cfg_dir.join(dst_rel), home, dry_run)?;
    }

    // first-login.d scripts (excluding addon-managed steps)
    let fl_src = root.join("first-login.d");
    if fl_src.is_dir() && let Ok(entries) = fs::read_dir(&fl_src) {
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if matches!(name_s.as_ref(), "10-github" | "20-gdrive" | "30-novpn") {
                continue;
            }
            if p.is_file() {
                copy_if_missing(&p, &cfg_dir.join("inerium/first-login.d").join(&name), dry_run)?;
            }
        }
    }

    Ok(Zone3Result {
        input_created,
        monitors_created,
    })
}

/// Deploys optional addon configs and first-login steps only when their tools are installed.
pub fn deploy_conditional_addons<F>(
    root: &Path,
    cfg_dir: &Path,
    dry_run: bool,
    has_cmd: F,
) -> Result<(), String>
where
    F: Fn(&str) -> bool,
{
    if has_cmd("gh") {
        let src = root.join("first-login.d/10-github");
        if src.is_file() {
            copy_if_missing(&src, &cfg_dir.join("inerium/first-login.d/10-github"), dry_run)?;
        }
    }

    if has_cmd("rclone") {
        let items = [
            ("first-login.d/20-gdrive", "inerium/first-login.d/20-gdrive"),
            ("config/rclone/filter.txt", "rclone/filter.txt"),
            ("config/systemd/user/gdrive.service", "systemd/user/gdrive.service"),
        ];
        for (src_rel, dst_rel) in items {
            let src = root.join(src_rel);
            if src.is_file() {
                copy_if_missing(&src, &cfg_dir.join(dst_rel), dry_run)?;
            }
        }
    }

    if has_cmd("novpn") {
        let src = root.join("first-login.d/30-novpn");
        if src.is_file() {
            copy_if_missing(&src, &cfg_dir.join("inerium/first-login.d/30-novpn"), dry_run)?;
        }
    }

    Ok(())
}

/// Deploys one-shot themes, wallpapers (by sentinel), and KDE color schemes.
pub fn deploy_assets_with_sentinels(
    root: &Path,
    cfg_dir: &Path,
    data_dir: &Path,
    dry_run: bool,
) -> Result<(), String> {
    // 1. Themes (~/.config/inerium/themes/ with .themes_initialized)
    let themes_dst = cfg_dir.join("inerium/themes");
    let themes_sentinel = themes_dst.join(".themes_initialized");
    let legacy_sentinel = data_dir.join("inerium/.themes_initialized");

    if !themes_sentinel.exists() && !legacy_sentinel.exists() {
        let themes_src = root.join("themes");
        if themes_src.is_dir() {
            if !dry_run {
                fs::create_dir_all(&themes_dst)
                    .map_err(|e| format!("mkdir {}: {e}", themes_dst.display()))?;
            }
            if let Ok(entries) = fs::read_dir(&themes_src) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    let name = entry.file_name();
                    if p.is_file()
                        && (p.extension().is_some_and(|e| e == "toml")
                            || name == "template.toml.example")
                    {
                        copy_if_missing(&p, &themes_dst.join(name), dry_run)?;
                    }
                }
            }
            if dry_run {
                println!("[CREATE] {}", themes_sentinel.display());
            } else {
                fs::write(&themes_sentinel, b"")
                    .map_err(|e| format!("write {}: {e}", themes_sentinel.display()))?;
            }
        }
    } else if dry_run {
        println!("[SKIP existing] themes initialized ({})", themes_dst.display());
    }

    // 2. Wallpapers (~/.local/share/inerium/wallpapers/ with .wallpapers_initialized)
    let walls_dst = data_dir.join("inerium/wallpapers");
    let walls_sentinel = walls_dst.join(".wallpapers_initialized");
    if !walls_sentinel.exists() {
        let walls_src = [root.join("assets/wallpapers"), root.join("wallpapers")]
            .into_iter()
            .find(|p| p.is_dir());
        if let Some(src_dir) = walls_src {
            if !dry_run {
                fs::create_dir_all(&walls_dst)
                    .map_err(|e| format!("mkdir {}: {e}", walls_dst.display()))?;
            }
            if let Ok(entries) = fs::read_dir(&src_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        copy_if_missing(&p, &walls_dst.join(entry.file_name()), dry_run)?;
                    }
                }
            }
            if dry_run {
                println!("[CREATE] {}", walls_sentinel.display());
            } else {
                fs::write(&walls_sentinel, b"")
                    .map_err(|e| format!("write {}: {e}", walls_sentinel.display()))?;
            }
        }
    } else if dry_run {
        println!("[SKIP existing] wallpapers initialized ({})", walls_dst.display());
    }

    // 3. KDE color-schemes (never overwrite existing)
    let cs_dst = data_dir.join("color-schemes");
    let cs_src = [
        root.join("local/share/color-schemes"),
        root.join("color-schemes"),
    ]
    .into_iter()
    .find(|p| p.is_dir());
    if let Some(src_dir) = cs_src && let Ok(entries) = fs::read_dir(&src_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().is_some_and(|e| e == "colors") {
                copy_if_missing(&p, &cs_dst.join(entry.file_name()), dry_run)?;
            }
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SyncOptions {
    pub dry_run: bool,
    pub overwrite_modified: bool,
}

#[derive(Debug, Default)]
pub struct SyncReport {
    pub created: Vec<std::path::PathBuf>,
    pub updated: Vec<std::path::PathBuf>,
    pub skipped_modified: Vec<std::path::PathBuf>,
    pub skipped_symlink: Vec<std::path::PathBuf>,
    pub unchanged: usize,
    pub backup_dir: Option<std::path::PathBuf>,
    pub theme_reapplied: Option<String>,
    pub hypr_reloaded: bool,
}

impl SyncReport {
    pub fn format_text(&self, dry_run: bool) -> String {
        let prefix = if dry_run { "[DRY-RUN] " } else { "" };
        let mut lines = Vec::new();
        for (tag, list) in [
            ("CREATE", &self.created),
            ("UPDATE", &self.updated),
            ("SKIP modified", &self.skipped_modified),
            ("SKIP symlink", &self.skipped_symlink),
        ] {
            for p in list {
                lines.push(format!("{prefix}[{tag}] {}", p.display()));
            }
        }
        if let Some(ref bdir) = self.backup_dir {
            lines.push(format!("[BACKUP] {}", bdir.display()));
        }
        if let Some(ref theme) = self.theme_reapplied {
            lines.push(format!("[THEME] reapplied '{theme}'"));
        }
        if self.hypr_reloaded {
            lines.push("[HYPRLAND] reloaded".to_string());
        }
        lines.push(format!(
            "Summary: {} created, {} updated, {} unchanged, {} skipped (modified), {} skipped (symlink)",
            self.created.len(),
            self.updated.len(),
            self.unchanged,
            self.skipped_modified.len(),
            self.skipped_symlink.len()
        ));
        lines.join("\n")
    }
}

enum BuiltinPayload {
    CopyFrom(std::path::PathBuf),
    RenderedBytes(Vec<u8>),
}

struct BuiltinEntry {
    manifest_key: String,
    dst: std::path::PathBuf,
    payload: BuiltinPayload,
    is_active_theme_candidate: bool,
    is_hypr_file: bool,
}

fn push_filtered_dir<P>(
    out: &mut Vec<BuiltinEntry>,
    src_dir: &Path,
    dst_dir: &Path,
    key_prefix: &str,
    is_hypr_file: bool,
    is_theme: bool,
    filter: P,
) where
    P: Fn(&Path) -> bool,
{
    let Ok(rd) = fs::read_dir(src_dir) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file() && filter(&p) {
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            out.push(BuiltinEntry {
                manifest_key: format!("{key_prefix}/{name_s}"),
                dst: dst_dir.join(&name),
                payload: BuiltinPayload::CopyFrom(p),
                is_active_theme_candidate: is_theme && name_s.ends_with(".toml"),
                is_hypr_file,
            });
        }
    }
}

fn render_template_bytes(tpl: &Path, home: &Path) -> Result<Vec<u8>, String> {
    let raw = fs::read_to_string(tpl).map_err(|e| format!("read {}: {e}", tpl.display()))?;
    let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
    Ok(raw
        .replace("__HOME__", &home.display().to_string())
        .replace("__USER__", &user)
        .into_bytes())
}

fn collect_builtin_entries<F>(
    root: &Path,
    cfg_dir: &Path,
    data_dir: &Path,
    home: &Path,
    has_cmd: F,
) -> Result<Vec<BuiltinEntry>, String>
where
    F: Fn(&str) -> bool,
{
    let mut entries = Vec::new();
    let cfg_src = root.join("config");

    // Zone 1: config/hypr/inerium/*.lua
    push_filtered_dir(
        &mut entries,
        &cfg_src.join("hypr/inerium"),
        &cfg_dir.join("hypr/inerium"),
        "config/hypr/inerium",
        true,
        false,
        |p| p.extension().is_some_and(|e| e == "lua"),
    );

    // Zone 3 static files (excluding mako/colors which is Zone 2 theme-generated)
    for &rel in STATIC_FILES {
        if rel == "mako/colors" {
            continue;
        }
        let src = cfg_src.join(rel);
        if src.is_file() {
            entries.push(BuiltinEntry {
                manifest_key: format!("config/{rel}"),
                dst: cfg_dir.join(rel),
                payload: BuiltinPayload::CopyFrom(src),
                is_active_theme_candidate: false,
                is_hypr_file: rel.starts_with("hypr/"),
            });
        }
    }

    // Globbed directories
    for &(rel_dir, ext) in GLOB_DIRS {
        push_filtered_dir(
            &mut entries,
            &cfg_src.join(rel_dir),
            &cfg_dir.join(rel_dir),
            &format!("config/{rel_dir}"),
            false,
            false,
            |p| p.extension().is_some_and(|e| e == ext),
        );
    }

    // Hyprland user config/*.lua (excluding colors.lua which is Zone 2 theme-generated)
    push_filtered_dir(
        &mut entries,
        &cfg_src.join("hypr/config"),
        &cfg_dir.join("hypr/config"),
        "config/hypr/config",
        true,
        false,
        |p| {
            p.extension().is_some_and(|e| e == "lua")
                && p.file_name().is_some_and(|n| n != "colors.lua")
        },
    );

    // Templates
    for &(tpl_rel, dst_rel) in TEMPLATES {
        let tpl = cfg_src.join(tpl_rel);
        if tpl.is_file() {
            let rendered = render_template_bytes(&tpl, home)?;
            entries.push(BuiltinEntry {
                manifest_key: format!("config/{dst_rel}"),
                dst: cfg_dir.join(dst_rel),
                payload: BuiltinPayload::RenderedBytes(rendered),
                is_active_theme_candidate: false,
                is_hypr_file: dst_rel.starts_with("hypr/"),
            });
        }
    }

    // first-login.d scripts (excluding conditional addons handled below)
    push_filtered_dir(
        &mut entries,
        &root.join("first-login.d"),
        &cfg_dir.join("inerium/first-login.d"),
        "config/inerium/first-login.d",
        false,
        false,
        |p| {
            p.file_name().is_none_or(|n| {
                !matches!(n.to_string_lossy().as_ref(), "10-github" | "20-gdrive" | "30-novpn")
            })
        },
    );

    // Conditional addons
    for (cmd, src_rel, dst_rel) in [
        ("gh", "first-login.d/10-github", "inerium/first-login.d/10-github"),
        ("rclone", "first-login.d/20-gdrive", "inerium/first-login.d/20-gdrive"),
        ("rclone", "config/rclone/filter.txt", "rclone/filter.txt"),
        ("rclone", "config/systemd/user/gdrive.service", "systemd/user/gdrive.service"),
        ("novpn", "first-login.d/30-novpn", "inerium/first-login.d/30-novpn"),
    ] {
        let src = root.join(src_rel);
        if has_cmd(cmd) && src.is_file() {
            entries.push(BuiltinEntry {
                manifest_key: format!("config/{dst_rel}"),
                dst: cfg_dir.join(dst_rel),
                payload: BuiltinPayload::CopyFrom(src),
                is_active_theme_candidate: false,
                is_hypr_file: false,
            });
        }
    }

    // Themes
    push_filtered_dir(
        &mut entries,
        &root.join("themes"),
        &cfg_dir.join("inerium/themes"),
        "themes",
        false,
        true,
        |p| {
            p.extension().is_some_and(|e| e == "toml")
                || p.file_name().is_some_and(|n| n == "template.toml.example")
        },
    );

    // Wallpapers
    if let Some(src_dir) = [root.join("assets/wallpapers"), root.join("wallpapers")]
        .into_iter()
        .find(|p| p.is_dir())
    {
        push_filtered_dir(
            &mut entries,
            &src_dir,
            &data_dir.join("inerium/wallpapers"),
            "wallpapers",
            false,
            false,
            |_| true,
        );
    }

    // KDE color-schemes
    if let Some(src_dir) = [root.join("local/share/color-schemes"), root.join("color-schemes")]
        .into_iter()
        .find(|p| p.is_dir())
    {
        push_filtered_dir(
            &mut entries,
            &src_dir,
            &data_dir.join("color-schemes"),
            "color-schemes",
            false,
            false,
            |p| p.extension().is_some_and(|e| e == "colors"),
        );
    }

    Ok(entries)
}

/// Records hashes of existing deployed built-in files into `asset_manifest.json` without overwriting.
pub fn record_initial_manifest(
    root: &Path,
    cfg_dir: &Path,
    data_dir: &Path,
    home: &Path,
    state_dir: &Path,
) -> Result<(), String> {
    let entries = collect_builtin_entries(root, cfg_dir, data_dir, home, crate::desktop::command_in_path)?;
    let mut manifest = super::manifest::load_manifest(state_dir);
    let mut changed = false;
    for entry in entries {
        if manifest.files.contains_key(&entry.manifest_key) || !entry.dst.is_file() || entry.dst.is_symlink() {
            continue;
        }
        if let Ok(bytes) = fs::read(&entry.dst) {
            manifest
                .files
                .insert(entry.manifest_key, super::manifest::sha256_hex(&bytes));
            changed = true;
        }
    }
    if changed {
        super::manifest::save_manifest(state_dir, &manifest)?;
    }
    Ok(())
}

/// Synchronizes built-in configs and assets using the SHA-256 manifest.
pub fn sync_builtin_assets(
    root: &Path,
    cfg_dir: &Path,
    data_dir: &Path,
    home: &Path,
    state_dir: &Path,
    opts: &SyncOptions,
) -> Result<SyncReport, String> {
    let entries = collect_builtin_entries(root, cfg_dir, data_dir, home, crate::desktop::command_in_path)?;
    let mut manifest = super::manifest::load_manifest(state_dir);
    let mut report = SyncReport::default();
    let mut manifest_dirty = false;
    let mut active_theme_updated = false;
    let mut hypr_updated = false;
    let active_theme_id = inerium_theme::get_current_theme_id();
    let active_theme_filename = format!("{active_theme_id}.toml");

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let lazy_backup_root = state_dir.join("backups").join(ts.to_string());

    for entry in entries {
        if entry.dst.is_symlink() {
            report.skipped_symlink.push(entry.dst);
            continue;
        }

        let src_bytes = match &entry.payload {
            BuiltinPayload::CopyFrom(p) => {
                fs::read(p).map_err(|e| format!("read {}: {e}", p.display()))?
            }
            BuiltinPayload::RenderedBytes(b) => b.clone(),
        };
        let src_hash = super::manifest::sha256_hex(&src_bytes);

        if !entry.dst.exists() {
            if !opts.dry_run {
                if let Some(parent) = entry.dst.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
                }
                fs::write(&entry.dst, &src_bytes)
                    .map_err(|e| format!("write {}: {e}", entry.dst.display()))?;
                manifest.files.insert(entry.manifest_key, src_hash);
                manifest_dirty = true;
            }
            if entry.is_hypr_file {
                hypr_updated = true;
            }
            report.created.push(entry.dst);
            continue;
        }

        let dst_bytes = fs::read(&entry.dst)
            .map_err(|e| format!("read {}: {e}", entry.dst.display()))?;
        let dst_hash = super::manifest::sha256_hex(&dst_bytes);

        if dst_hash == src_hash {
            if manifest.files.get(&entry.manifest_key) != Some(&src_hash) && !opts.dry_run {
                manifest.files.insert(entry.manifest_key, src_hash);
                manifest_dirty = true;
            }
            report.unchanged += 1;
            continue;
        }

        let is_unmodified = manifest.files.get(&entry.manifest_key) == Some(&dst_hash);
        if is_unmodified || opts.overwrite_modified {
            if !opts.dry_run {
                if !is_unmodified && opts.overwrite_modified {
                    let backup_dst = lazy_backup_root.join(&entry.manifest_key);
                    if let Some(bp) = backup_dst.parent() {
                        fs::create_dir_all(bp)
                            .map_err(|e| format!("mkdir {}: {e}", bp.display()))?;
                    }
                    fs::write(&backup_dst, &dst_bytes)
                        .map_err(|e| format!("backup {}: {e}", backup_dst.display()))?;
                    if report.backup_dir.is_none() {
                        report.backup_dir = Some(lazy_backup_root.clone());
                    }
                }
                if let Some(parent) = entry.dst.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
                }
                fs::write(&entry.dst, &src_bytes)
                    .map_err(|e| format!("write {}: {e}", entry.dst.display()))?;
                manifest.files.insert(entry.manifest_key, src_hash);
                manifest_dirty = true;
            }
            if entry.is_active_theme_candidate
                && entry.dst.file_name().is_some_and(|n| n == active_theme_filename.as_str())
            {
                active_theme_updated = true;
            }
            if entry.is_hypr_file {
                hypr_updated = true;
            }
            report.updated.push(entry.dst);
        } else {
            report.skipped_modified.push(entry.dst);
        }
    }

    if manifest_dirty && !opts.dry_run {
        super::manifest::save_manifest(state_dir, &manifest)?;
    }

    if !opts.dry_run {
        if active_theme_updated && inerium_theme::set_theme_by_id(&active_theme_id).is_ok() {
            report.theme_reapplied = Some(active_theme_id);
        }
        if hypr_updated && std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            let ok = std::process::Command::new("hyprctl")
                .arg("reload")
                .status()
                .is_ok_and(|s| s.success());
            report.hypr_reloaded = ok;
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deploy_conditional_addons() {
        let base = std::env::temp_dir().join(format!("inerium-addons-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");

        for rel in [
            "first-login.d/10-github",
            "first-login.d/20-gdrive",
            "first-login.d/30-novpn",
            "config/rclone/filter.txt",
            "config/systemd/user/gdrive.service",
        ] {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, b"test\n").unwrap();
        }

        // 1. None installed -> nothing deployed
        let cfg_none = base.join("cfg_none");
        deploy_conditional_addons(&root, &cfg_none, false, |_| false).unwrap();
        assert!(!cfg_none.join("inerium/first-login.d/10-github").exists());
        assert!(!cfg_none.join("inerium/first-login.d/20-gdrive").exists());
        assert!(!cfg_none.join("inerium/first-login.d/30-novpn").exists());
        assert!(!cfg_none.join("rclone/filter.txt").exists());
        assert!(!cfg_none.join("systemd/user/gdrive.service").exists());

        // 2. Only rclone installed -> only rclone assets deployed
        let cfg_rclone = base.join("cfg_rclone");
        deploy_conditional_addons(&root, &cfg_rclone, false, |c| c == "rclone").unwrap();
        assert!(cfg_rclone.join("inerium/first-login.d/20-gdrive").is_file());
        assert!(cfg_rclone.join("rclone/filter.txt").is_file());
        assert!(cfg_rclone.join("systemd/user/gdrive.service").is_file());
        assert!(!cfg_rclone.join("inerium/first-login.d/10-github").exists());
        assert!(!cfg_rclone.join("inerium/first-login.d/30-novpn").exists());

        // 3. gh + novpn installed -> only 10-github & 30-novpn deployed
        let cfg_gh_novpn = base.join("cfg_gh_novpn");
        deploy_conditional_addons(&root, &cfg_gh_novpn, false, |c| matches!(c, "gh" | "novpn"))
            .unwrap();
        assert!(cfg_gh_novpn.join("inerium/first-login.d/10-github").is_file());
        assert!(cfg_gh_novpn.join("inerium/first-login.d/30-novpn").is_file());
        assert!(!cfg_gh_novpn.join("inerium/first-login.d/20-gdrive").exists());
        assert!(!cfg_gh_novpn.join("rclone/filter.txt").exists());
        assert!(!cfg_gh_novpn.join("systemd/user/gdrive.service").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_sync_zone1_and_needs_sync_symlink_protection() {
        let base = std::env::temp_dir().join(format!("inerium-z1-sync-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");
        let cfg = base.join("cfg");
        let src_z1 = root.join("config/hypr/inerium");
        let dst_z1 = cfg.join("hypr/inerium");
        fs::create_dir_all(&src_z1).unwrap();
        fs::create_dir_all(&dst_z1).unwrap();

        let src_rules = src_z1.join("rules.lua");
        let src_extra = src_z1.join("extra.lua");
        fs::write(&src_rules, b"-- new rules\n").unwrap();
        fs::write(&src_extra, b"-- extra\n").unwrap();

        assert!(zone1_needs_sync(&root, &cfg).unwrap());

        let updated = sync_zone1(&root, &cfg, false).unwrap();
        assert_eq!(updated, 2);
        assert!(!zone1_needs_sync(&root, &cfg).unwrap());

        // Replace rules.lua with a symlink pointing to a different content
        let sym_target = base.join("custom_rules.lua");
        fs::write(&sym_target, b"-- custom symlinked rules\n").unwrap();
        let dst_rules = dst_z1.join("rules.lua");
        fs::remove_file(&dst_rules).unwrap();
        std::os::unix::fs::symlink(&sym_target, &dst_rules).unwrap();

        assert!(zone1_needs_sync(&root, &cfg).unwrap());
        let updated_after = sync_zone1(&root, &cfg, false).unwrap();
        assert_eq!(updated_after, 0);
        assert!(dst_rules.is_symlink());
        assert_eq!(fs::read(&sym_target).unwrap(), b"-- custom symlinked rules\n");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_sync_builtin_assets_safe_and_force_with_backup() {
        let base = std::env::temp_dir().join(format!("inerium-sync-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("root");
        let cfg = base.join("cfg");
        let data = base.join("data");
        let home = base.join("home");
        let state = base.join("state");

        fs::create_dir_all(root.join("config/mako")).unwrap();
        fs::create_dir_all(root.join("config/kitty")).unwrap();
        fs::create_dir_all(root.join("themes")).unwrap();
        fs::write(root.join("config/mako/config"), b"mako v1\n").unwrap();
        fs::write(root.join("config/kitty/kitty.conf"), b"kitty v1\n").unwrap();
        fs::write(root.join("themes/kanagawa.toml"), b"theme v1\n").unwrap();

        // 1. Initial sync creates all built-in files and populates manifest
        let r1 = sync_builtin_assets(
            &root,
            &cfg,
            &data,
            &home,
            &state,
            &SyncOptions {
                dry_run: false,
                overwrite_modified: false,
            },
        )
        .unwrap();
        assert_eq!(r1.created.len(), 3);
        assert!(r1.backup_dir.is_none());

        // 2. Idempotent second sync -> all unchanged
        let r2 = sync_builtin_assets(
            &root,
            &cfg,
            &data,
            &home,
            &state,
            &SyncOptions {
                dry_run: false,
                overwrite_modified: false,
            },
        )
        .unwrap();
        assert_eq!(r2.unchanged, 3);
        assert!(r2.updated.is_empty());

        // 3. User modifies mako/config; leaves kitty.conf untouched; adds custom file
        fs::write(cfg.join("mako/config"), b"user custom mako\n").unwrap();
        fs::write(cfg.join("inerium/themes/my_custom.toml"), b"custom\n").unwrap();

        // Upstream updates both mako/config and kitty.conf
        fs::write(root.join("config/mako/config"), b"mako v2\n").unwrap();
        fs::write(root.join("config/kitty/kitty.conf"), b"kitty v2\n").unwrap();

        // 4. Safe sync updates kitty.conf, skips mako/config, preserves custom file
        let r3 = sync_builtin_assets(
            &root,
            &cfg,
            &data,
            &home,
            &state,
            &SyncOptions {
                dry_run: false,
                overwrite_modified: false,
            },
        )
        .unwrap();
        assert_eq!(r3.updated, vec![cfg.join("kitty/kitty.conf")]);
        assert_eq!(r3.skipped_modified, vec![cfg.join("mako/config")]);
        assert_eq!(fs::read_to_string(cfg.join("kitty/kitty.conf")).unwrap(), "kitty v2\n");
        assert_eq!(fs::read_to_string(cfg.join("mako/config")).unwrap(), "user custom mako\n");
        assert!(cfg.join("inerium/themes/my_custom.toml").is_file());

        // 5. Force sync overwrites mako/config and creates a backup
        let r4 = sync_builtin_assets(
            &root,
            &cfg,
            &data,
            &home,
            &state,
            &SyncOptions {
                dry_run: false,
                overwrite_modified: true,
            },
        )
        .unwrap();
        assert_eq!(r4.updated, vec![cfg.join("mako/config")]);
        assert_eq!(fs::read_to_string(cfg.join("mako/config")).unwrap(), "mako v2\n");
        let bdir = r4.backup_dir.expect("backup dir should be created");
        assert_eq!(
            fs::read_to_string(bdir.join("config/mako/config")).unwrap(),
            "user custom mako\n"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
