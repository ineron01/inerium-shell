#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use gtk4::prelude::*;
use gtk4::{Align, GestureClick, Orientation};
use inerium_i18n::tr;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub player_name: String,
    pub art_url: String,
    pub position_str: String,
    pub length_str: String,
    pub position_us: u64,
    pub length_us: u64,
    pub is_playing: bool,
}

fn sanitize_meta(s: &str) -> String {
    s.replace(['\r', '\n'], " ").trim().to_string()
}

pub(crate) fn parse_playerctl_metadata(text: &str) -> Option<MediaInfo> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut parts = trimmed.split("@|@");
    let title = sanitize_meta(parts.next()?);
    let artist = sanitize_meta(parts.next()?);
    let album = sanitize_meta(parts.next()?);
    let art_url = parts.next()?.trim().to_string();
    let position_str = parts.next()?.trim().to_string();
    let length_str = parts.next()?.trim().to_string();
    let is_playing = parts.next()?.trim().eq_ignore_ascii_case("playing");
    let player_name = parts.next().map(sanitize_meta).unwrap_or_default();
    let position_us = parts
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let length_us = parts
        .next()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);

    Some(MediaInfo {
        title,
        artist,
        album,
        player_name,
        art_url,
        position_str,
        length_str,
        position_us,
        length_us,
        is_playing,
    })
}

pub fn query_media_info() -> Option<MediaInfo> {
    let out = Command::new("timeout")
        .args([
            "2",
            "playerctl",
            "metadata",
            "--format",
            "{{title}}@|@{{artist}}@|@{{album}}@|@{{mpris:artUrl}}@|@{{duration(position)}}@|@{{duration(mpris:length)}}@|@{{status}}@|@{{playerName}}@|@{{position}}@|@{{mpris:length}}",
        ])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .ok()?;

    if !out.status.success() {
        return None;
    }

    let text = String::from_utf8_lossy(&out.stdout);
    parse_playerctl_metadata(&text)
}

pub(crate) fn url_decode(s: &str) -> String {
    let mut result = Vec::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%'
            && let Some(hex_bytes) = bytes.get(i + 1..i + 3)
            && let Ok(hex_str) = std::str::from_utf8(hex_bytes)
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            result.push(val);
            i += 3;
            continue;
        }
        result.push(b);
        i += 1;
    }
    String::from_utf8_lossy(&result).into_owned()
}

fn get_art_cache_path(url: &str) -> (PathBuf, PathBuf, PathBuf) {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    let hash = hasher.finish();
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp"));
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let target = runtime_dir.join(format!("inerium-art-{:x}.png", hash));
    let tmp = runtime_dir.join(format!(
        "inerium-art-{:x}-{}-{}.tmp",
        hash,
        std::process::id(),
        seq
    ));
    (runtime_dir, target, tmp)
}

fn cleanup_old_art_cache(dir: &Path, keep_max: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with("inerium-art-") && name_str.ends_with(".png") {
                let mtime = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                Some((mtime, entry.path()))
            } else {
                None
            }
        })
        .collect();

    if files.len() <= keep_max {
        return;
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in files.into_iter().skip(keep_max) {
        let _ = std::fs::remove_file(path);
    }
}

fn get_player_badge(name: &str) -> (&'static str, String) {
    let lower = name.to_lowercase();
    if lower.contains("chrom") {
        ("󰊯", "Chromium".to_string())
    } else if lower.contains("firef") {
        ("󰈹", "Firefox".to_string())
    } else if lower.contains("spot") {
        ("󰓇", "Spotify".to_string())
    } else if lower.contains("mpv") {
        ("󰐹", "MPV".to_string())
    } else if !name.is_empty() {
        ("󰎆", name.to_string())
    } else {
        ("󰎆", tr("Media", "Медиа").to_string())
    }
}

fn resolve_art(url: &str, tx: &async_channel::Sender<MediaMsg>) -> (Option<PathBuf>, String) {
    if url.is_empty() {
        return (None, String::new());
    }

    if let Some(file_path) = url.strip_prefix("file://") {
        let p = PathBuf::from(url_decode(file_path));
        if p.exists() {
            (Some(p), url.to_string())
        } else {
            (None, url.to_string())
        }
    } else if url.starts_with("http://") || url.starts_with("https://") {
        let (runtime_dir, cache_p, tmp_p) = get_art_cache_path(url);
        if cache_p.exists() {
            (Some(cache_p), url.to_string())
        } else {
            let target_url = url.to_string();
            let target_path = cache_p.clone();
            let tx = tx.clone();
            thread::spawn(move || {
                let status = Command::new("curl")
                    .args([
                        "-fsSL",
                        "--proto",
                        "=https,http",
                        "--proto-redir",
                        "=https,http",
                        "--max-filesize",
                        "10485760",
                        "--max-time",
                        "3",
                        "-o",
                        tmp_p.to_str().unwrap_or(""),
                        &target_url,
                    ])
                    .stdin(Stdio::null())
                    .status();
                if let Ok(st) = status
                    && st.success()
                    && tmp_p.exists()
                {
                    let _ = std::fs::rename(&tmp_p, &target_path);
                    if target_path.exists() {
                        cleanup_old_art_cache(&runtime_dir, 16);
                        let _ = tx.send_blocking(MediaMsg::UpdateArt(target_url, Some(target_path)));
                        return;
                    }
                }
                let _ = std::fs::remove_file(&tmp_p);
                let _ = tx.send_blocking(MediaMsg::UpdateArt(target_url, None));
            });
            (None, url.to_string())
        }
    } else {
        (None, url.to_string())
    }
}

#[derive(Debug)]
pub enum MediaMsg {
    PollTick,
    UpdateInfo(Option<MediaInfo>),
    ControlFinished(Option<MediaInfo>),
    UpdateArt(String, Option<PathBuf>),
    PlayPause,
    Previous,
    Next,
    Seek(f64),
    Back,
}

struct MediaState {
    info: MediaInfo,
    art_path: Option<PathBuf>,
    last_art_url: String,
    control_busy: bool,
    poll_in_flight: Arc<AtomicBool>,
    nav_cb: Box<dyn Fn(&str) + 'static>,
    #[allow(dead_code)]
    close_cb: Box<dyn Fn() + 'static>,
}

struct ViewWidgets {
    player_badge: gtk4::Label,
    status_pill: gtk4::Label,
    art_pic: gtk4::Picture,
    art_fallback: gtk4::Label,
    title_lbl: gtk4::Label,
    artist_lbl: gtk4::Label,
    progress_bar: gtk4::ProgressBar,
    pos_lbl: gtk4::Label,
    len_lbl: gtk4::Label,
    play_btn: gtk4::Button,
}

fn sync_art(widgets: &ViewWidgets, art_path: &Option<PathBuf>) {
    widgets.art_pic.set_filename(art_path.as_deref());
    let has_art = art_path.is_some();
    widgets.art_pic.set_visible(has_art);
    widgets.art_fallback.set_visible(!has_art);
}

fn sync_info(widgets: &ViewWidgets, info: &MediaInfo) {
    let (ico, badge_text) = get_player_badge(&info.player_name);
    widgets
        .player_badge
        .set_label(&format!("{}  {}", ico, badge_text));

    if info.is_playing {
        widgets.status_pill.set_css_classes(&["media-status-pill"]);
        widgets
            .status_pill
            .set_label(tr("󰐊  Playing", "󰐊  Играет"));
    } else {
        widgets
            .status_pill
            .set_css_classes(&["media-status-pill", "paused"]);
        widgets
            .status_pill
            .set_label(tr("󰏤  Paused", "󰏤  Пауза"));
    }

    if info.title.is_empty() {
        widgets
            .title_lbl
            .set_label(tr("Nothing playing", "Ничего не воспроизводится"));
        widgets
            .artist_lbl
            .set_label(tr("Waiting for media stream...", "Ожидание медиапотока..."));
    } else {
        widgets.title_lbl.set_label(&info.title);
        if !info.album.is_empty() && info.album != info.title && info.album != info.artist {
            widgets
                .artist_lbl
                .set_label(&format!("{} · {}", info.artist, info.album));
        } else if !info.artist.is_empty() {
            widgets.artist_lbl.set_label(&info.artist);
        } else {
            widgets
                .artist_lbl
                .set_label(tr("Unknown artist", "Неизвестный исполнитель"));
        }
    }

    let fraction = if info.length_us > 0 {
        (info.position_us as f64 / info.length_us as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    widgets.progress_bar.set_fraction(fraction);

    widgets.pos_lbl.set_label(if !info.position_str.is_empty() {
        &info.position_str
    } else {
        "0:00"
    });
    widgets.len_lbl.set_label(if !info.length_str.is_empty() {
        &info.length_str
    } else {
        "0:00"
    });

    widgets
        .play_btn
        .set_label(if info.is_playing { "󰏤" } else { "󰐊" });
}

fn apply_info(
    state: &mut MediaState,
    widgets: &ViewWidgets,
    opt_info: Option<MediaInfo>,
    tx: &async_channel::Sender<MediaMsg>,
) {
    let info = opt_info.unwrap_or_default();
    if info.art_url != state.last_art_url {
        let (path, url) = resolve_art(&info.art_url, tx);
        if state.art_path != path {
            state.art_path = path;
            sync_art(widgets, &state.art_path);
        }
        state.last_art_url = url;
    }
    state.info = info;
    sync_info(widgets, &state.info);
}

fn spawn_playerctl_control(arg: &'static str, tx: async_channel::Sender<MediaMsg>) {
    thread::spawn(move || {
        let _ = Command::new("timeout")
            .args(["2", "playerctl", arg])
            .env("LC_ALL", "C.UTF-8")
            .stdin(Stdio::null())
            .output();
        thread::sleep(Duration::from_millis(120));
        let fresh = query_media_info();
        let _ = tx.send_blocking(MediaMsg::ControlFinished(fresh));
    });
}

fn build_widgets(tx: &async_channel::Sender<MediaMsg>) -> (gtk4::Box, ViewWidgets) {
    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.add_css_class("popup-container");
    root.set_size_request(390, -1);

    // 1. Header (Back, Player Badge, Spacer, Status Pill)
    let header = gtk4::Box::new(Orientation::Horizontal, 8);
    header.set_valign(Align::Center);

    let back_btn = gtk4::Button::with_label(tr("‹ Back", "‹ Назад"));
    back_btn.add_css_class("back-btn");
    back_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        back_btn.connect_clicked(move |_| {
            let _ = tx.try_send(MediaMsg::Back);
        });
    }

    let (ico, badge_text) = get_player_badge("");
    let player_badge = gtk4::Label::new(Some(&format!("{}  {}", ico, badge_text)));
    player_badge.add_css_class("media-badge");
    player_badge.set_halign(Align::Start);
    player_badge.set_valign(Align::Center);

    let header_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    header_spacer.set_hexpand(true);

    let status_pill = gtk4::Label::new(Some(tr("󰏤  Paused", "󰏤  Пауза")));
    status_pill.set_valign(Align::Center);
    status_pill.set_css_classes(&["media-status-pill", "paused"]);

    header.append(&back_btn);
    header.append(&player_badge);
    header.append(&header_spacer);
    header.append(&status_pill);
    root.append(&header);

    // 2. Track Info Card (Art, Title, Artist/Album)
    let card = gtk4::Box::new(Orientation::Horizontal, 12);
    card.add_css_class("media-card");

    let art_box = gtk4::Box::new(Orientation::Vertical, 0);
    art_box.add_css_class("media-art-box");
    art_box.set_size_request(64, 64);
    art_box.set_valign(Align::Center);

    let art_pic = gtk4::Picture::new();
    art_pic.add_css_class("media-art");
    art_pic.set_size_request(64, 64);
    art_pic.set_content_fit(gtk4::ContentFit::Contain);
    art_pic.set_can_shrink(true);
    art_pic.set_visible(false);

    let art_fallback = gtk4::Label::new(Some("󰎆"));
    art_fallback.add_css_class("media-art-fallback");
    art_fallback.set_valign(Align::Center);
    art_fallback.set_halign(Align::Center);
    art_fallback.set_hexpand(true);
    art_fallback.set_vexpand(true);
    art_fallback.set_visible(true);

    art_box.append(&art_pic);
    art_box.append(&art_fallback);

    let info_box = gtk4::Box::new(Orientation::Vertical, 3);
    info_box.set_valign(Align::Center);
    info_box.set_hexpand(true);

    let title_lbl = gtk4::Label::new(Some(tr("Nothing playing", "Ничего не воспроизводится")));
    title_lbl.add_css_class("media-title");
    title_lbl.set_xalign(0.0);
    title_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    title_lbl.set_max_width_chars(25);

    let artist_lbl = gtk4::Label::new(Some(tr(
        "Waiting for media stream...",
        "Ожидание медиапотока...",
    )));
    artist_lbl.add_css_class("media-artist");
    artist_lbl.set_xalign(0.0);
    artist_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    artist_lbl.set_max_width_chars(27);

    info_box.append(&title_lbl);
    info_box.append(&artist_lbl);

    card.append(&art_box);
    card.append(&info_box);
    root.append(&card);

    // 3. Progress Bar & Time Timestamps
    let progress_box = gtk4::Box::new(Orientation::Vertical, 4);
    progress_box.set_margin_start(4);
    progress_box.set_margin_end(4);

    let progress_bar = gtk4::ProgressBar::new();
    progress_bar.add_css_class("media-progress");
    progress_bar.set_fraction(0.0);

    {
        let tx = tx.clone();
        let gesture = GestureClick::new();
        gesture.connect_pressed(move |g, _, x, _| {
            if let Some(w) = g.widget() {
                let width = w.width() as f64;
                if width > 0.0 {
                    let frac = (x / width).clamp(0.0, 1.0);
                    let _ = tx.try_send(MediaMsg::Seek(frac));
                }
            }
        });
        progress_bar.add_controller(gesture);
    }

    let time_box = gtk4::Box::new(Orientation::Horizontal, 0);

    let pos_lbl = gtk4::Label::new(Some("0:00"));
    pos_lbl.add_css_class("media-time");
    pos_lbl.set_halign(Align::Start);

    let time_spacer = gtk4::Box::new(Orientation::Horizontal, 0);
    time_spacer.set_hexpand(true);

    let len_lbl = gtk4::Label::new(Some("0:00"));
    len_lbl.add_css_class("media-time");
    len_lbl.set_halign(Align::End);

    time_box.append(&pos_lbl);
    time_box.append(&time_spacer);
    time_box.append(&len_lbl);

    progress_box.append(&progress_bar);
    progress_box.append(&time_box);
    root.append(&progress_box);

    // 4. Playback Controls (Prev, Play/Pause, Next)
    let controls = gtk4::Box::new(Orientation::Horizontal, 14);
    controls.set_halign(Align::Center);
    controls.set_margin_top(2);
    controls.set_margin_bottom(2);

    let prev_btn = gtk4::Button::with_label("󰒮");
    prev_btn.add_css_class("media-btn");
    {
        let tx = tx.clone();
        prev_btn.connect_clicked(move |_| {
            let _ = tx.try_send(MediaMsg::Previous);
        });
    }

    let play_btn = gtk4::Button::with_label("󰐊");
    play_btn.add_css_class("play-btn");
    {
        let tx = tx.clone();
        play_btn.connect_clicked(move |_| {
            let _ = tx.try_send(MediaMsg::PlayPause);
        });
    }

    let next_btn = gtk4::Button::with_label("󰒭");
    next_btn.add_css_class("media-btn");
    {
        let tx = tx.clone();
        next_btn.connect_clicked(move |_| {
            let _ = tx.try_send(MediaMsg::Next);
        });
    }

    controls.append(&prev_btn);
    controls.append(&play_btn);
    controls.append(&next_btn);
    root.append(&controls);

    let widgets = ViewWidgets {
        player_badge,
        status_pill,
        art_pic,
        art_fallback,
        title_lbl,
        artist_lbl,
        progress_bar,
        pos_lbl,
        len_lbl,
        play_btn,
    };

    (root, widgets)
}

pub fn build_media_view<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let (tx, rx) = async_channel::unbounded::<MediaMsg>();
    let (root, widgets) = build_widgets(&tx);

    let mut state = MediaState {
        info: MediaInfo::default(),
        art_path: None,
        last_art_url: String::new(),
        control_busy: false,
        poll_in_flight: Arc::new(AtomicBool::new(false)),
        nav_cb: Box::new(nav_cb),
        close_cb: Box::new(close_cb),
    };

    // Initial metadata fetch
    {
        let tx = tx.clone();
        thread::spawn(move || {
            let info = query_media_info();
            let _ = tx.send_blocking(MediaMsg::UpdateInfo(info));
        });
    }

    // Message loop on GTK main thread
    {
        let tx = tx.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    MediaMsg::PollTick => {
                        if state
                            .poll_in_flight
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            let tx = tx.clone();
                            let in_flight = Arc::clone(&state.poll_in_flight);
                            thread::spawn(move || {
                                struct PollGuard(Arc<AtomicBool>);
                                impl Drop for PollGuard {
                                    fn drop(&mut self) {
                                        self.0.store(false, Ordering::Release);
                                    }
                                }
                                let _guard = PollGuard(in_flight);
                                let info = query_media_info();
                                let _ = tx.send_blocking(MediaMsg::UpdateInfo(info));
                            });
                        }
                    }
                    MediaMsg::UpdateInfo(opt_info) => {
                        apply_info(&mut state, &widgets, opt_info, &tx);
                    }
                    MediaMsg::ControlFinished(opt_info) => {
                        state.control_busy = false;
                        apply_info(&mut state, &widgets, opt_info, &tx);
                    }
                    MediaMsg::UpdateArt(url, path) => {
                        if url == state.last_art_url && state.art_path != path {
                            state.art_path = path;
                            sync_art(&widgets, &state.art_path);
                        }
                    }
                    MediaMsg::PlayPause => {
                        if state.control_busy {
                            continue;
                        }
                        state.control_busy = true;
                        if !state.info.title.is_empty() {
                            state.info.is_playing = !state.info.is_playing;
                            sync_info(&widgets, &state.info);
                        }
                        spawn_playerctl_control("play-pause", tx.clone());
                    }
                    MediaMsg::Previous => {
                        if state.control_busy {
                            continue;
                        }
                        state.control_busy = true;
                        spawn_playerctl_control("previous", tx.clone());
                    }
                    MediaMsg::Next => {
                        if state.control_busy {
                            continue;
                        }
                        state.control_busy = true;
                        spawn_playerctl_control("next", tx.clone());
                    }
                    MediaMsg::Seek(frac) => {
                        if state.control_busy {
                            continue;
                        }
                        let total_us = state.info.length_us;
                        if total_us > 0 {
                            state.control_busy = true;
                            let target_us = ((total_us as f64) * frac).round() as u64;
                            state.info.position_us = target_us;
                            sync_info(&widgets, &state.info);
                            let target_sec = (total_us as f64 / 1_000_000.0) * frac;
                            let tx = tx.clone();
                            thread::spawn(move || {
                                let _ = Command::new("timeout")
                                    .args([
                                        "2",
                                        "playerctl",
                                        "position",
                                        &format!("{:.1}", target_sec),
                                    ])
                                    .env("LC_ALL", "C.UTF-8")
                                    .stdin(Stdio::null())
                                    .output();
                                let fresh = query_media_info();
                                let _ = tx.send_blocking(MediaMsg::ControlFinished(fresh));
                            });
                        }
                    }
                    MediaMsg::Back => {
                        (state.nav_cb)("control");
                    }
                }
            }
        });
    }

    // Periodic 1-second refresh timer while root widget is mapped
    let root_weak = root.downgrade();
    let tx_timer = tx.clone();
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let timer_id_cb = Rc::clone(&timer_id);
    let source_id = glib::timeout_add_local(Duration::from_millis(1000), move || {
        let Some(r) = root_weak.upgrade() else {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        if r.is_mapped()
            && let Err(async_channel::TrySendError::Closed(_)) =
                tx_timer.try_send(MediaMsg::PollTick)
        {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
    *timer_id.borrow_mut() = Some(source_id);

    // Clean up timer and close channel on widget destroy
    root.connect_destroy(move |_| {
        if let Some(id) = timer_id.borrow_mut().take() {
            id.remove();
        }
        tx.close();
    });

    (root, 390, 210, Box::new(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_playerctl_metadata_and_sanitize() {
        let raw = "Track\nTitle@|@Artist\r\nName@|@Album\nOne@|@https://example.com/a.jpg@|@1:15@|@3:30@|@Playing@|@spotify@|@75000000@|@210000000";
        let info = parse_playerctl_metadata(raw).expect("should parse metadata");
        assert_eq!(info.title, "Track Title");
        assert_eq!(info.artist, "Artist  Name");
        assert_eq!(info.album, "Album One");
        assert!(info.is_playing);
        assert_eq!(info.player_name, "spotify");
        assert_eq!(info.position_us, 75_000_000);
        assert_eq!(info.length_us, 210_000_000);
    }

    #[test]
    fn test_url_decode() {
        assert_eq!(
            url_decode("/home/user/My%20Music/Track%231.png"),
            "/home/user/My Music/Track#1.png"
        );
        assert_eq!(url_decode("/plain/path%ZZ"), "/plain/path%ZZ");
    }
}
