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
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use inerium_i18n::tr;

pub const PACKET_FLATPAK_ID: &str = "io.github.nozwock.Packet";
pub const RQUICKSHARE_FLATPAK_IDS: &[&str] = &[
    "dev.martichou.rquickshare",
    "io.github.martichou.rquickshare",
    "app.rquickshare.RQuickShare",
];
pub const QUICK_SHARE_KIO_FILENAME: &str = "inerium-quick-share.desktop";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickShareClient {
    PacketNative,
    PacketFlatpak,
    RQuickShareX,
    RQuickShareNext,
    RQuickShare,
    RQuickShareFlatpak(&'static str),
}

impl QuickShareClient {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::PacketNative => "Packet",
            Self::PacketFlatpak => "Packet (Flatpak)",
            Self::RQuickShareX => "RQuickShare-X",
            Self::RQuickShareNext => "RQuickShare Next",
            Self::RQuickShare => "RQuickShare",
            Self::RQuickShareFlatpak(_) => "RQuickShare (Flatpak)",
        }
    }

    pub fn build_command(self, files: &[String]) -> (String, Vec<String>) {
        match self {
            Self::PacketNative => ("packet".to_string(), files.to_vec()),
            Self::PacketFlatpak => {
                let mut args = Vec::with_capacity(2 + files.len());
                args.push("run".to_string());
                args.push(PACKET_FLATPAK_ID.to_string());
                args.extend_from_slice(files);
                ("flatpak".to_string(), args)
            }
            Self::RQuickShareX => ("rquickshare-x".to_string(), files.to_vec()),
            Self::RQuickShareNext => ("rquickshare-next".to_string(), files.to_vec()),
            Self::RQuickShare => ("rquickshare".to_string(), files.to_vec()),
            Self::RQuickShareFlatpak(app_id) => {
                let mut args = Vec::with_capacity(2 + files.len());
                args.push("run".to_string());
                args.push(app_id.to_string());
                args.extend_from_slice(files);
                ("flatpak".to_string(), args)
            }
        }
    }
}

pub fn detect_client_with(
    has_cmd: impl Fn(&str) -> bool,
    flatpak_app_dirs: &[PathBuf],
) -> Option<QuickShareClient> {
    if has_cmd("packet") {
        return Some(QuickShareClient::PacketNative);
    }
    if has_cmd("flatpak")
        && flatpak_app_dirs
            .iter()
            .any(|dir| dir.join(PACKET_FLATPAK_ID).is_dir())
    {
        return Some(QuickShareClient::PacketFlatpak);
    }
    if has_cmd("rquickshare-x") {
        return Some(QuickShareClient::RQuickShareX);
    }
    if has_cmd("rquickshare-next") {
        return Some(QuickShareClient::RQuickShareNext);
    }
    if has_cmd("rquickshare") {
        return Some(QuickShareClient::RQuickShare);
    }
    if has_cmd("flatpak") {
        for &app_id in RQUICKSHARE_FLATPAK_IDS {
            if flatpak_app_dirs.iter().any(|dir| dir.join(app_id).is_dir()) {
                return Some(QuickShareClient::RQuickShareFlatpak(app_id));
            }
        }
    }
    None
}

pub fn default_flatpak_app_dirs() -> Vec<PathBuf> {
    vec![
        inerium_hw::sysfs::data_dir().join("flatpak/app"),
        PathBuf::from("/var/lib/flatpak/app"),
    ]
}

fn has_quick_share_cmd(name: &str) -> bool {
    super::command_in_path(name) || super::is_executable_file(&Path::new("/usr/bin").join(name))
}

pub fn detect_quick_share_client() -> Option<QuickShareClient> {
    detect_client_with(has_quick_share_cmd, &default_flatpak_app_dirs())
}

pub fn launch_quick_share(files: &[String]) -> Result<QuickShareClient, String> {
    let client = detect_quick_share_client().ok_or_else(|| {
        tr(
            "Quick Share client not found (install Packet or RQuickShare)",
            "Клиент Quick Share не найден (установите Packet или RQuickShare)",
        )
        .to_string()
    })?;

    let (prog, args) = client.build_command(files);

    if super::command_in_path("uwsm") {
        let mut cmd = Command::new("uwsm");
        cmd.arg("app")
            .arg("--")
            .arg(&prog)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if cmd.spawn().is_ok() {
            return Ok(client);
        }
    }

    Command::new(&prog)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to launch {}: {e}", client.display_name()))?;

    Ok(client)
}

pub fn run_quick_share(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("Usage: inerium-ctl quick-share [FILES...]");
        return Ok(());
    }

    match launch_quick_share(args) {
        Ok(_) => Ok(()),
        Err(err) => {
            let _ = Command::new("notify-send")
                .args([
                    "-a",
                    "Quick Share",
                    "-i",
                    "preferences-system",
                    "Quick Share",
                    tr(
                        "Client not found. Install Packet in Inerium Settings -> Modules.",
                        "Клиент не найден. Установите Packet в Inerium Settings -> Модули.",
                    ),
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            Err(err)
        }
    }
}

pub fn quick_share_kio_path() -> PathBuf {
    inerium_hw::sysfs::data_dir()
        .join("kio/servicemenus")
        .join(QUICK_SHARE_KIO_FILENAME)
}

pub fn kio_exec_for_client(client: Option<QuickShareClient>) -> String {
    match client {
        Some(c) => {
            let (prog, args) = c.build_command(&[]);
            if args.is_empty() {
                format!("{prog} %F")
            } else {
                format!("{prog} {} %F", args.join(" "))
            }
        }
        None => "inerium-ctl quick-share %F".to_string(),
    }
}

pub fn render_quick_share_kio_desktop_for(client: Option<QuickShareClient>) -> String {
    let exec = kio_exec_for_client(client);
    format!(
        "\
[Desktop Entry]
Type=Service
MimeType=application/octet-stream;all/allfiles;
Actions=SendQuickShare;
Icon=document-send

[Desktop Action SendQuickShare]
Name=Send via Quick Share
Name[ru]=Отправить через Quick Share
Icon=document-send
Exec={exec}
"
    )
}

pub fn render_quick_share_kio_desktop() -> String {
    render_quick_share_kio_desktop_for(detect_quick_share_client())
}

pub fn is_quick_share_kio_enabled_at(path: &Path) -> bool {
    path.is_file()
}

pub fn is_quick_share_kio_enabled() -> bool {
    is_quick_share_kio_enabled_at(&quick_share_kio_path())
}

pub fn set_quick_share_kio_enabled_at_with(
    path: &Path,
    enabled: bool,
    client: Option<QuickShareClient>,
) -> Result<(), String> {
    if path.is_symlink() {
        return Err(format!(
            "Refusing to modify symlinked KIO desktop file: {}",
            path.display()
        ));
    }

    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
        }
        let tmp_name = format!(
            ".{}.tmp.{}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("inerium"),
            std::process::id()
        );
        let tmp_path = path.with_file_name(tmp_name);
        let rendered = render_quick_share_kio_desktop_for(client);
        let mut file = fs::File::create(&tmp_path)
            .map_err(|e| format!("Failed creating {}: {e}", tmp_path.display()))?;
        if let Err(e) = file.write_all(rendered.as_bytes()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed writing {}: {e}", tmp_path.display()));
        }
        if let Err(e) = file.sync_all() {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed syncing {}: {e}", tmp_path.display()));
        }
        if let Err(e) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Failed renaming to {}: {e}", path.display()));
        }
    } else if let Err(e) = fs::remove_file(path)
        && e.kind() != ErrorKind::NotFound
    {
        return Err(format!("Failed removing {}: {e}", path.display()));
    }

    Ok(())
}

pub fn set_quick_share_kio_enabled_at(path: &Path, enabled: bool) -> Result<(), String> {
    set_quick_share_kio_enabled_at_with(path, enabled, detect_quick_share_client())
}

fn trigger_kbuildsycoca6() {
    if super::command_in_path("kbuildsycoca6") {
        let _ = Command::new("kbuildsycoca6")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn set_quick_share_kio_enabled(enabled: bool) -> Result<(), String> {
    set_quick_share_kio_enabled_at(&quick_share_kio_path(), enabled)?;
    trigger_kbuildsycoca6();
    Ok(())
}

/// Refreshes an existing KIO service menu file if enabled and outdated for the active client.
pub fn sync_quick_share_kio_if_enabled_at(
    path: &Path,
    client: Option<QuickShareClient>,
) -> Result<bool, String> {
    if path.is_symlink() || !path.is_file() || client.is_none() {
        return Ok(false);
    }
    let expected = render_quick_share_kio_desktop_for(client);
    if fs::read_to_string(path).ok().as_deref() == Some(expected.as_str()) {
        return Ok(false);
    }
    set_quick_share_kio_enabled_at_with(path, true, client)?;
    Ok(true)
}

pub fn sync_quick_share_kio_if_enabled(client: Option<QuickShareClient>) -> Result<bool, String> {
    let updated = sync_quick_share_kio_if_enabled_at(&quick_share_kio_path(), client)?;
    if updated {
        trigger_kbuildsycoca6();
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn detect_client_with_respects_priority_and_flatpak_dirs() {
        let tmp = std::env::temp_dir().join(format!("inerium-qs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let fp_dir = tmp.join("flatpak/app");
        fs::create_dir_all(&fp_dir).unwrap();

        // 1. PacketNative wins over everything
        assert_eq!(
            detect_client_with(
                |c| matches!(c, "packet" | "flatpak" | "rquickshare-x" | "rquickshare-next" | "rquickshare"),
                std::slice::from_ref(&fp_dir)
            ),
            Some(QuickShareClient::PacketNative)
        );

        // 2. rquickshare-x detected when Packet is absent
        assert_eq!(
            detect_client_with(|c| matches!(c, "flatpak" | "rquickshare-x"), std::slice::from_ref(&fp_dir)),
            Some(QuickShareClient::RQuickShareX)
        );

        // 3. rquickshare-next and rquickshare fallback order
        assert_eq!(
            detect_client_with(|c| matches!(c, "rquickshare-next" | "rquickshare"), std::slice::from_ref(&fp_dir)),
            Some(QuickShareClient::RQuickShareNext)
        );
        assert_eq!(
            detect_client_with(|c| c == "rquickshare", std::slice::from_ref(&fp_dir)),
            Some(QuickShareClient::RQuickShare)
        );

        // 4. Flatpak with installed Packet app wins over RQuickShare variants
        fs::create_dir_all(fp_dir.join(PACKET_FLATPAK_ID)).unwrap();
        assert_eq!(
            detect_client_with(|c| matches!(c, "flatpak" | "rquickshare-x"), std::slice::from_ref(&fp_dir)),
            Some(QuickShareClient::PacketFlatpak)
        );

        // 5. Flatpak RQuickShare fallback when only RQuickShare flatpak exists
        let _ = fs::remove_dir_all(fp_dir.join(PACKET_FLATPAK_ID));
        fs::create_dir_all(fp_dir.join("dev.martichou.rquickshare")).unwrap();
        assert_eq!(
            detect_client_with(|c| c == "flatpak", std::slice::from_ref(&fp_dir)),
            Some(QuickShareClient::RQuickShareFlatpak("dev.martichou.rquickshare"))
        );

        // 6. None when no client is available
        assert_eq!(detect_client_with(|_| false, &[fp_dir]), None);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn build_command_formats_with_and_without_files() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(
            QuickShareClient::PacketNative.build_command(&empty),
            ("packet".to_string(), vec![])
        );
        assert_eq!(
            QuickShareClient::PacketFlatpak.build_command(&empty),
            (
                "flatpak".to_string(),
                vec!["run".to_string(), PACKET_FLATPAK_ID.to_string()]
            )
        );
        assert_eq!(
            QuickShareClient::RQuickShareX.build_command(&empty),
            ("rquickshare-x".to_string(), vec![])
        );
        assert_eq!(
            QuickShareClient::RQuickShareNext.build_command(&empty),
            ("rquickshare-next".to_string(), vec![])
        );
        assert_eq!(
            QuickShareClient::RQuickShare.build_command(&empty),
            ("rquickshare".to_string(), vec![])
        );

        let files = vec!["/tmp/a.png".to_string(), "/tmp/b.pdf".to_string()];
        assert_eq!(
            QuickShareClient::PacketNative.build_command(&files),
            ("packet".to_string(), files.clone())
        );
        assert_eq!(
            QuickShareClient::PacketFlatpak.build_command(&files),
            (
                "flatpak".to_string(),
                vec![
                    "run".to_string(),
                    PACKET_FLATPAK_ID.to_string(),
                    "/tmp/a.png".to_string(),
                    "/tmp/b.pdf".to_string(),
                ]
            )
        );
        assert_eq!(
            QuickShareClient::RQuickShareX.build_command(&files),
            ("rquickshare-x".to_string(), files.clone())
        );
        assert_eq!(
            QuickShareClient::RQuickShareNext.build_command(&files),
            ("rquickshare-next".to_string(), files.clone())
        );
        assert_eq!(
            QuickShareClient::RQuickShare.build_command(&files),
            ("rquickshare".to_string(), files)
        );
    }

    #[test]
    fn kio_desktop_exec_resolves_detected_client_and_syncs() {
        assert_eq!(
            kio_exec_for_client(Some(QuickShareClient::RQuickShareX)),
            "rquickshare-x %F"
        );
        assert_eq!(
            kio_exec_for_client(Some(QuickShareClient::RQuickShareNext)),
            "rquickshare-next %F"
        );
        assert_eq!(
            kio_exec_for_client(Some(QuickShareClient::PacketNative)),
            "packet %F"
        );
        assert_eq!(
            kio_exec_for_client(Some(QuickShareClient::PacketFlatpak)),
            "flatpak run io.github.nozwock.Packet %F"
        );
        assert_eq!(kio_exec_for_client(None), "inerium-ctl quick-share %F");

        let rendered = render_quick_share_kio_desktop_for(Some(QuickShareClient::RQuickShareX));
        assert!(rendered.contains("Exec=rquickshare-x %F"));
        assert!(rendered.contains("Name[ru]=Отправить через Quick Share"));
    }

    #[test]
    fn quick_share_kio_enable_disable_and_symlink_guard() {
        let tmp = std::env::temp_dir().join(format!("inerium-qs-kio-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let desktop_path = tmp.join("kio/servicemenus").join(QUICK_SHARE_KIO_FILENAME);
        assert!(!is_quick_share_kio_enabled_at(&desktop_path));

        set_quick_share_kio_enabled_at_with(
            &desktop_path,
            true,
            Some(QuickShareClient::RQuickShareX),
        )
        .unwrap();
        assert!(is_quick_share_kio_enabled_at(&desktop_path));
        let content = fs::read_to_string(&desktop_path).unwrap();
        assert!(content.contains("Exec=rquickshare-x %F"));
        assert!(content.contains("Name[ru]=Отправить через Quick Share"));

        // Sync skips when already up-to-date and updates when client changes
        assert!(!sync_quick_share_kio_if_enabled_at(
            &desktop_path,
            Some(QuickShareClient::RQuickShareX)
        )
        .unwrap());
        assert!(sync_quick_share_kio_if_enabled_at(
            &desktop_path,
            Some(QuickShareClient::PacketNative)
        )
        .unwrap());
        assert!(fs::read_to_string(&desktop_path)
            .unwrap()
            .contains("Exec=packet %F"));

        set_quick_share_kio_enabled_at_with(&desktop_path, false, None).unwrap();
        assert!(!is_quick_share_kio_enabled_at(&desktop_path));
        // Idempotent disable when missing
        set_quick_share_kio_enabled_at_with(&desktop_path, false, None).unwrap();

        // Symlink guard
        let target = tmp.join("target.desktop");
        fs::write(&target, "keep\n").unwrap();
        std::os::unix::fs::symlink(&target, &desktop_path).unwrap();
        assert!(set_quick_share_kio_enabled_at_with(&desktop_path, true, None).is_err());
        assert!(set_quick_share_kio_enabled_at_with(&desktop_path, false, None).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep\n");

        let _ = fs::remove_dir_all(&tmp);
    }
}
