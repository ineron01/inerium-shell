#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::ffi::CString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use inerium_i18n::tr;
use inerium_tools::ipc::hyprland::get_socket2;
use inerium_tools::sys::posix::{
    posix_close, posix_inotify_add_watch, posix_inotify_init1, posix_read, IN_CLOEXEC, IN_CREATE,
    IN_DELETE,
};

const WEBCAM_SYSFS: &str = "/sys/devices/platform/msi-ec/webcam";
const LAYOUT_DEBOUNCE_MS: u64 = 400;

pub fn parse_layout_event(line: &str) -> Option<(&str, &str)> {
    let payload = line.strip_prefix("activelayout>>")?;
    let layout = payload
        .split_once(',')
        .map(|(_, l)| l)
        .unwrap_or(payload)
        .trim();
    if layout.is_empty() {
        return None;
    }

    let key = layout
        .split([' ', '(', ','])
        .next()
        .unwrap_or("")
        .to_lowercase();
    let res = match key.as_str() {
        "english" => ("EN · English", "input-keyboard-symbolic"),
        "russian" => ("RU · Русский", "input-keyboard-symbolic"),
        _ => (layout, "input-keyboard-symbolic"),
    };
    Some(res)
}

pub struct LayoutDebouncer {
    last_layout: Option<String>,
    last_time: Option<Instant>,
    window: Duration,
}

impl LayoutDebouncer {
    pub fn new(window: Duration) -> Self {
        Self {
            last_layout: None,
            last_time: None,
            window,
        }
    }

    pub fn should_emit(&mut self, msg: &str, now: Instant) -> bool {
        if self.last_layout.as_deref() == Some(msg)
            && self
                .last_time
                .is_some_and(|t| now.saturating_duration_since(t) < self.window)
        {
            return false;
        }

        self.last_layout = Some(msg.to_string());
        self.last_time = Some(now);
        true
    }
}

pub fn buffer_has_video_event(buf: &[u8]) -> bool {
    const HEADER_SIZE: usize = 16;
    let mut offset: usize = 0;

    while offset
        .checked_add(HEADER_SIZE)
        .is_some_and(|end| end <= buf.len())
    {
        let Some(len_start) = offset.checked_add(12) else {
            break;
        };
        let Some(len_end) = offset.checked_add(HEADER_SIZE) else {
            break;
        };
        let Some(len_bytes) = buf.get(len_start..len_end) else {
            break;
        };
        let Ok(len_arr) = <[u8; 4]>::try_from(len_bytes) else {
            break;
        };
        let name_len = u32::from_ne_bytes(len_arr) as usize;

        let name_start = len_end;
        let Some(name_end) = name_start.checked_add(name_len) else {
            break;
        };
        if name_end > buf.len() {
            break;
        }

        if name_len > 0
            && let Some(name_bytes) = buf.get(name_start..name_end)
        {
            let trimmed = match name_bytes.iter().position(|&b| b == 0) {
                Some(nul_pos) => name_bytes.get(..nul_pos).unwrap_or(&[]),
                None => name_bytes,
            };
            if let Ok(name_str) = std::str::from_utf8(trimmed)
                && name_str.starts_with("video")
            {
                return true;
            }
        }

        offset = name_end;
    }

    false
}

fn is_physical_video_node(dev_name: &str) -> bool {
    let sysfs = Path::new("/sys/class/video4linux").join(dev_name);
    if let Ok(target) = fs::canonicalize(&sysfs)
        && target.to_string_lossy().contains("/devices/virtual/")
    {
        return false;
    }
    true
}

fn webcam_state() -> bool {
    if Path::new(WEBCAM_SYSFS).exists() {
        let ec_on = fs::read_to_string(WEBCAM_SYSFS)
            .map(|s| s.trim() == "on")
            .unwrap_or(false);
        if !ec_on {
            return false;
        }
    }

    if let Ok(entries) = fs::read_dir("/dev") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("video") && is_physical_video_node(&name) {
                return true;
            }
        }
    }

    false
}

fn layout_watcher() {
    let mut debouncer = LayoutDebouncer::new(Duration::from_millis(LAYOUT_DEBOUNCE_MS));

    loop {
        if let Some(s2_path) = get_socket2()
            && let Ok(stream) = UnixStream::connect(s2_path)
        {
            let reader = BufReader::new(stream);
            for line in reader.lines().map_while(Result::ok) {
                if let Some((msg, icon)) = parse_layout_event(&line)
                    && debouncer.should_emit(msg, Instant::now())
                {
                    crate::views::osd::dispatch_custom(icon.to_string(), msg.to_string());
                }
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}

fn webcam_watcher() {
    let mut prev = webcam_state();

    let fd = match posix_inotify_init1(IN_CLOEXEC) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("[inerium-shell] Failed to init inotify for webcam watcher: {e}");
            return;
        }
    };

    let dev_cstr = match CString::new("/dev") {
        Ok(c) => c,
        Err(_) => {
            let _ = posix_close(fd);
            return;
        }
    };

    if let Err(e) = posix_inotify_add_watch(fd, &dev_cstr, IN_CREATE | IN_DELETE) {
        eprintln!("[inerium-shell] Failed to add inotify watch on /dev: {e}");
        let _ = posix_close(fd);
        return;
    }

    let mut buf = [0u8; 4096];
    loop {
        let n = match posix_read(fd, &mut buf) {
            Ok(0) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
            Ok(n) => n,
        };

        let valid_buf = buf.get(..n).unwrap_or(&[]);
        if buffer_has_video_event(valid_buf) {
            // Small pause for sysfs sync
            thread::sleep(Duration::from_millis(50));
            let cur = webcam_state();
            if cur != prev {
                prev = cur;
                if cur {
                    crate::views::osd::dispatch_custom(
                        "camera-web-symbolic".to_string(),
                        tr("Webcam enabled", "Веб-камера включена").to_string(),
                    );
                } else {
                    crate::views::osd::dispatch_custom(
                        "camera-disabled-symbolic".to_string(),
                        tr("Webcam disabled", "Веб-камера выключена").to_string(),
                    );
                }
            }
        }
    }

    let _ = posix_close(fd);
}

pub fn start_watchers() {
    if let Err(e) = thread::Builder::new()
        .name("inerium-osd-layout".to_string())
        .spawn(layout_watcher)
    {
        eprintln!("[inerium-shell] Failed to spawn layout watcher: {e}");
    }

    if let Err(e) = thread::Builder::new()
        .name("inerium-osd-webcam".to_string())
        .spawn(webcam_watcher)
    {
        eprintln!("[inerium-shell] Failed to spawn webcam watcher: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_inotify_event(name: &str) -> Vec<u8> {
        let mut name_bytes = name.as_bytes().to_vec();
        name_bytes.push(0);
        // Align to 4 bytes like kernel inotify_event
        while !name_bytes.len().is_multiple_of(4) {
            name_bytes.push(0);
        }
        let len = name_bytes.len() as u32;

        let mut buf = Vec::with_capacity(16 + name_bytes.len());
        buf.extend_from_slice(&1i32.to_ne_bytes()); // wd
        buf.extend_from_slice(&IN_CREATE.to_ne_bytes()); // mask
        buf.extend_from_slice(&0u32.to_ne_bytes()); // cookie
        buf.extend_from_slice(&len.to_ne_bytes()); // len
        buf.extend_from_slice(&name_bytes);
        buf
    }

    #[test]
    fn test_parse_layout_event() {
        assert_eq!(
            parse_layout_event("activelayout>>at-translated-set-2-keyboard,English (US)"),
            Some(("EN · English", "input-keyboard-symbolic"))
        );
        assert_eq!(
            parse_layout_event("activelayout>>telink-vxe-v87-2.4g-dongle-keyboard,Russian"),
            Some(("RU · Русский", "input-keyboard-symbolic"))
        );
        assert_eq!(
            parse_layout_event("activelayout>>device,German"),
            Some(("German", "input-keyboard-symbolic"))
        );
        assert_eq!(
            parse_layout_event(
                "activelayout>>at-translated-set-2-keyboard,English (US, intl., with dead keys)"
            ),
            Some(("EN · English", "input-keyboard-symbolic"))
        );
        assert_eq!(
            parse_layout_event("activelayout>>device,German, intl."),
            Some(("German, intl.", "input-keyboard-symbolic"))
        );
        assert_eq!(parse_layout_event("workspace>>1"), None);
    }

    #[test]
    fn test_layout_debouncer() {
        let mut debouncer = LayoutDebouncer::new(Duration::from_millis(400));
        let t0 = Instant::now();

        assert!(debouncer.should_emit("EN · English", t0));
        assert!(!debouncer.should_emit("EN · English", t0 + Duration::from_millis(100)));
        assert!(debouncer.should_emit("EN · English", t0 + Duration::from_millis(450)));

        let t1 = t0 + Duration::from_millis(450);
        assert!(debouncer.should_emit("RU · Русский", t1 + Duration::from_millis(50)));
    }

    #[test]
    fn test_buffer_has_video_event() {
        let video_ev = make_inotify_event("video0");
        assert!(buffer_has_video_event(&video_ev));

        let hidraw_ev = make_inotify_event("hidraw0");
        assert!(!buffer_has_video_event(&hidraw_ev));

        let mut two_events = make_inotify_event("hidraw0");
        two_events.extend_from_slice(&make_inotify_event("video2"));
        assert!(buffer_has_video_event(&two_events));

        // Truncated header
        assert!(!buffer_has_video_event(&[1, 2, 3, 4]));

        // Corrupted len pointing past buffer end
        let mut bad_len = Vec::new();
        bad_len.extend_from_slice(&1i32.to_ne_bytes());
        bad_len.extend_from_slice(&IN_CREATE.to_ne_bytes());
        bad_len.extend_from_slice(&0u32.to_ne_bytes());
        bad_len.extend_from_slice(&9999u32.to_ne_bytes());
        bad_len.extend_from_slice(b"video0\0\0");
        assert!(!buffer_has_video_event(&bad_len));
    }
}
