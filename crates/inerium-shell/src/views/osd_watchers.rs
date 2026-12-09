#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::{BTreeSet, HashMap};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use inerium_i18n::tr;
use inerium_tools::ipc::hyprland::get_socket2;
use inerium_tools::sys::posix::{
    posix_close, posix_inotify_add_watch, posix_inotify_init1, posix_poll, posix_read, PollFd,
    IN_CLOEXEC, IN_CREATE, IN_DELETE, IN_NONBLOCK, O_CLOEXEC, O_NONBLOCK, POLLERR, POLLHUP,
    POLLIN,
};

const WEBCAM_SYSFS: &str = "/sys/devices/platform/msi-ec/webcam";
const LAYOUT_DEBOUNCE_MS: u64 = 400;
const EV_LED: u16 = 0x11;
const LED_NUML: u16 = 0x00;
const LED_CAPSL: u16 = 0x01;
const LED_SCROLLL: u16 = 0x02;
const INPUT_EVENT_SIZE: usize = std::mem::size_of::<usize>() * 2 + 8;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockLedKind {
    Caps,
    Num,
    Scroll,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LockLedTracker {
    caps: Option<bool>,
    num: Option<bool>,
    scroll: Option<bool>,
}

impl LockLedTracker {
    pub fn seed_from_sysfs(&mut self) {
        self.caps = read_sysfs_led_state("::capslock");
        self.num = read_sysfs_led_state("::numlock");
        self.scroll = read_sysfs_led_state("::scrolllock");
    }

    /// Updates state for `code` and returns `Some((kind, active))` only on a transition.
    pub fn update(&mut self, code: u16, active: bool) -> Option<(LockLedKind, bool)> {
        let (slot, kind) = match code {
            LED_CAPSL => (&mut self.caps, LockLedKind::Caps),
            LED_NUML => (&mut self.num, LockLedKind::Num),
            LED_SCROLLL => (&mut self.scroll, LockLedKind::Scroll),
            _ => return None,
        };
        if *slot == Some(active) {
            return None;
        }
        *slot = Some(active);
        Some((kind, active))
    }
}

/// Parses Linux `struct input_event` records from `buf` and returns `(led_code, active)` pairs
/// for `EV_LED` events.
pub fn parse_input_led_events(buf: &[u8]) -> Vec<(u16, bool)> {
    let time_bytes = std::mem::size_of::<usize>() * 2;
    let mut events = Vec::new();
    for chunk in buf.as_chunks::<INPUT_EVENT_SIZE>().0 {
        let Some(type_bytes) = chunk.get(time_bytes..time_bytes + 2) else {
            continue;
        };
        let Some(code_bytes) = chunk.get(time_bytes + 2..time_bytes + 4) else {
            continue;
        };
        let Some(val_bytes) = chunk.get(time_bytes + 4..time_bytes + 8) else {
            continue;
        };
        let Ok(kind) = <[u8; 2]>::try_from(type_bytes).map(u16::from_ne_bytes) else {
            continue;
        };
        if kind != EV_LED {
            continue;
        }
        let Ok(code) = <[u8; 2]>::try_from(code_bytes).map(u16::from_ne_bytes) else {
            continue;
        };
        let Ok(value) = <[u8; 4]>::try_from(val_bytes).map(i32::from_ne_bytes) else {
            continue;
        };
        events.push((code, value != 0));
    }
    events
}

fn read_sysfs_led_state(suffix: &str) -> Option<bool> {
    let entries = fs::read_dir("/sys/class/leds").ok()?;
    let mut found = false;
    let mut any_on = false;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(suffix) {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(entry.path().join("brightness")) {
            found = true;
            if raw.trim() != "0" {
                any_on = true;
            }
        }
    }
    found.then_some(any_on)
}

fn discover_keyboard_event_paths() -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    let Ok(entries) = fs::read_dir("/sys/class/leds") else {
        return paths;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with("::capslock")
            && !name.ends_with("::numlock")
            && !name.ends_with("::scrolllock")
        {
            continue;
        }
        let Ok(resolved) = fs::canonicalize(entry.path()) else {
            continue;
        };
        let Some(input_dir) = resolved.parent() else {
            continue;
        };
        let Ok(sub_entries) = fs::read_dir(input_dir) else {
            continue;
        };
        for sub in sub_entries.flatten() {
            let ev_name = sub.file_name().to_string_lossy().into_owned();
            if ev_name.starts_with("event") {
                paths.insert(PathBuf::from("/dev/input").join(ev_name));
            }
        }
    }
    paths
}

fn sync_keyboard_fds(devices: &mut HashMap<PathBuf, File>, warned_eacces: &mut bool) {
    let desired = discover_keyboard_event_paths();
    devices.retain(|path, _| desired.contains(path));

    for path in desired {
        if devices.contains_key(&path) {
            continue;
        }
        match OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK | O_CLOEXEC)
            .open(&path)
        {
            Ok(file) => {
                devices.insert(path, file);
            }
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                if !*warned_eacces {
                    *warned_eacces = true;
                    eprintln!(
                        "[inerium-shell] Cannot open {} for lock-key OSD (add user to 'input' group): {err}",
                        path.display()
                    );
                }
            }
            Err(_) => {}
        }
    }
}

fn format_lock_led_osd(kind: LockLedKind, active: bool) -> (&'static str, &'static str) {
    match (kind, active) {
        (LockLedKind::Caps, true) => ("󰪛", tr("Caps Lock: On", "Caps Lock: Вкл")),
        (LockLedKind::Caps, false) => ("󰪛", tr("Caps Lock: Off", "Caps Lock: Выкл")),
        (LockLedKind::Num, true) => ("󰎠", tr("Num Lock: On", "Num Lock: Вкл")),
        (LockLedKind::Num, false) => ("󰎠", tr("Num Lock: Off", "Num Lock: Выкл")),
        (LockLedKind::Scroll, true) => ("󰌌", tr("Scroll Lock: On", "Scroll Lock: Вкл")),
        (LockLedKind::Scroll, false) => ("󰌌", tr("Scroll Lock: Off", "Scroll Lock: Выкл")),
    }
}

fn lock_keys_watcher() {
    let mut tracker = LockLedTracker::default();
    tracker.seed_from_sysfs();

    let inotify_fd = match posix_inotify_init1(IN_CLOEXEC | IN_NONBLOCK) {
        Ok(fd) => fd,
        Err(e) => {
            eprintln!("[inerium-shell] Failed to init inotify for lock-key watcher: {e}");
            return;
        }
    };

    let Ok(input_cstr) = CString::new("/dev/input") else {
        let _ = posix_close(inotify_fd);
        return;
    };

    if let Err(e) = posix_inotify_add_watch(inotify_fd, &input_cstr, IN_CREATE | IN_DELETE) {
        eprintln!("[inerium-shell] Failed to watch /dev/input for lock-key OSD: {e}");
        let _ = posix_close(inotify_fd);
        return;
    }

    let mut devices: HashMap<PathBuf, File> = HashMap::new();
    let mut warned_eacces = false;
    sync_keyboard_fds(&mut devices, &mut warned_eacces);

    let mut buf = [0u8; INPUT_EVENT_SIZE * 32];
    let mut inotify_buf = [0u8; 4096];

    loop {
        let mut active_paths: Vec<PathBuf> = devices.keys().cloned().collect();
        active_paths.sort();

        let mut pollfds = Vec::with_capacity(1 + active_paths.len());
        pollfds.push(PollFd {
            fd: inotify_fd,
            events: POLLIN,
            revents: 0,
        });
        for path in &active_paths {
            if let Some(file) = devices.get(path) {
                pollfds.push(PollFd {
                    fd: file.as_raw_fd(),
                    events: POLLIN,
                    revents: 0,
                });
            }
        }

        match posix_poll(&mut pollfds, -1) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }

        let mut rescan_needed = false;
        if let Some(in_pfd) = pollfds.first()
            && (in_pfd.revents & POLLIN) != 0
        {
            while let Ok(n) = posix_read(inotify_fd, &mut inotify_buf) {
                if n == 0 {
                    break;
                }
            }
            rescan_needed = true;
        }

        let mut dropped_paths = Vec::new();
        for (idx, path) in active_paths.iter().enumerate() {
            let Some(pfd) = pollfds.get(idx + 1) else {
                continue;
            };
            if (pfd.revents & (POLLERR | POLLHUP)) != 0 {
                dropped_paths.push(path.clone());
                continue;
            }
            if (pfd.revents & POLLIN) != 0
                && let Some(file) = devices.get_mut(path)
            {
                loop {
                    match file.read(&mut buf) {
                        Ok(0) => {
                            dropped_paths.push(path.clone());
                            break;
                        }
                        Ok(n) => {
                            let valid = buf.get(..n).unwrap_or(&[]);
                            for (code, active) in parse_input_led_events(valid) {
                                if let Some((kind, state)) = tracker.update(code, active) {
                                    let (icon, msg) = format_lock_led_osd(kind, state);
                                    crate::views::osd::dispatch_custom(
                                        icon.to_string(),
                                        msg.to_string(),
                                    );
                                }
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => {
                            dropped_paths.push(path.clone());
                            break;
                        }
                    }
                }
            }
        }

        for path in dropped_paths {
            devices.remove(&path);
        }

        if rescan_needed {
            thread::sleep(Duration::from_millis(80));
            sync_keyboard_fds(&mut devices, &mut warned_eacces);
        }
    }

    let _ = posix_close(inotify_fd);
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

    if let Err(e) = thread::Builder::new()
        .name("inerium-osd-lockkeys".to_string())
        .spawn(lock_keys_watcher)
    {
        eprintln!("[inerium-shell] Failed to spawn lock-keys watcher: {e}");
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

    fn make_input_event(kind: u16, code: u16, value: i32) -> Vec<u8> {
        let mut buf = Vec::with_capacity(INPUT_EVENT_SIZE);
        buf.extend_from_slice(&0usize.to_ne_bytes()); // tv_sec
        buf.extend_from_slice(&0usize.to_ne_bytes()); // tv_usec
        buf.extend_from_slice(&kind.to_ne_bytes());
        buf.extend_from_slice(&code.to_ne_bytes());
        buf.extend_from_slice(&value.to_ne_bytes());
        buf
    }

    #[test]
    fn test_parse_input_led_events_filters_and_decodes() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&make_input_event(0x01, 58, 1)); // EV_KEY ignored
        buf.extend_from_slice(&make_input_event(EV_LED, LED_CAPSL, 1));
        buf.extend_from_slice(&make_input_event(0x00, 0, 0)); // EV_SYN ignored
        buf.extend_from_slice(&make_input_event(EV_LED, LED_NUML, 0));
        buf.extend_from_slice(&make_input_event(EV_LED, LED_SCROLLL, 1));

        assert_eq!(
            parse_input_led_events(&buf),
            vec![(LED_CAPSL, true), (LED_NUML, false), (LED_SCROLLL, true)]
        );
        assert!(parse_input_led_events(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn test_lock_led_tracker_deduplicates_transitions() {
        let mut tracker = LockLedTracker::default();
        assert_eq!(
            tracker.update(LED_CAPSL, true),
            Some((LockLedKind::Caps, true))
        );
        // Duplicate from second keyboard is suppressed
        assert_eq!(tracker.update(LED_CAPSL, true), None);
        assert_eq!(
            tracker.update(LED_CAPSL, false),
            Some((LockLedKind::Caps, false))
        );
        assert_eq!(
            tracker.update(LED_NUML, true),
            Some((LockLedKind::Num, true))
        );
        assert_eq!(tracker.update(99, true), None);
    }
}
