use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

#[inline]
pub fn read_sysfs_u32(path: &Path) -> Option<u32> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 32];
    let n = file.read(&mut buf).ok()?;
    std::str::from_utf8(&buf[..n]).ok()?.trim().parse().ok()
}

#[inline]
pub fn read_sysfs_i64_opt(path: &Path) -> Option<i64> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 32];
    let n = file.read(&mut buf).ok()?;
    std::str::from_utf8(&buf[..n]).ok()?.trim().parse().ok()
}

#[inline]
pub fn read_sysfs_i64(path: &Path) -> i64 {
    read_sysfs_i64_opt(path).unwrap_or(0)
}

#[inline]
pub fn read_sysfs_string(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 64];
    let n = file.read(&mut buf).ok()?;
    Some(std::str::from_utf8(&buf[..n]).ok()?.trim().to_string())
}

#[inline]
pub fn read_sysfs_str(path: &Path) -> String {
    read_sysfs_string(path).unwrap_or_default()
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"))
}

pub fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"))
}

/// Returns ordered asset search directories following:
/// `$XDG_CONFIG_HOME -> $XDG_DATA_HOME -> /usr/share/inerium-shell`
/// with repository/legacy fallbacks.
pub fn asset_search_dirs(subdir: &str) -> Vec<PathBuf> {
    let home = home_dir();
    let data = data_dir();
    let mut dirs = vec![
        config_dir().join("inerium").join(subdir),
        data.join("inerium").join(subdir),
        data.join("inerium/shell/assets").join(subdir),
        data.join("inerium-shell/assets").join(subdir),
    ];

    if let Some(shell_dir) = std::env::var_os("INERIUM_SHELL_DIR").filter(|v| !v.is_empty()) {
        let base = PathBuf::from(shell_dir);
        dirs.push(base.join(subdir));
        dirs.push(base.join("assets").join(subdir));
    }

    dirs.push(home.join("inerium-shell/assets").join(subdir));
    dirs.push(home.join("Repos/inerium-shell/assets").join(subdir));
    dirs.push(PathBuf::from("/usr/share/inerium-shell").join(subdir));
    dirs.push(PathBuf::from("/usr/share/inerium").join(subdir));
    dirs
}
