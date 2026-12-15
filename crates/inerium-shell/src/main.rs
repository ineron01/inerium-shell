#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::cell::RefCell;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use gdk4::prelude::*;
use gdk4::Key;
use gtk4::prelude::*;
use gtk4::{Application, ApplicationWindow, CssProvider, EventControllerKey};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde_json::Value;

mod hw;
mod theme;
mod views;

macro_rules! log_debug {
    ($($arg:tt)*) => {
        if cfg!(debug_assertions) || std::env::var_os("INERIUM_DEBUG").is_some() {
            eprintln!($($arg)*);
        }
    };
}

fn get_sock_path() -> PathBuf {
    inerium_tools::sys::runtime_dir().join("inerium-popups.sock")
}

fn get_cursor_pos() -> (i32, i32) {
    if let Ok(v) = inerium_tools::ipc::hyprland::query_json::<Value>("cursorpos")
        && let (Some(x), Some(y)) = (
            v.get("x").and_then(|v| v.as_i64()),
            v.get("y").and_then(|v| v.as_i64()),
        )
    {
        return (x as i32, y as i32);
    }
    (0, 0)
}

fn get_cursor_and_monitor() -> (i32, i32, i32, i32, i32, i32, String) {
    inerium_tools::ipc::hyprland::get_cursor_and_monitor()
        .unwrap_or((960, 540, 0, 0, 1920, 1080, String::new()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PopupEdge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct PopupAnchor {
    x: Option<i32>,
    y: Option<i32>,
    monitor: Option<String>,
    edge: PopupEdge,
}

fn is_launcher_view(view: &str) -> bool {
    views::launcher::LauncherMode::parse_mode(view).is_some()
}

fn is_modal_view(view: &str) -> bool {
    view == "power" || is_launcher_view(view)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MonitorGeom {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PopupSize {
    w: i32,
    h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlacementKind {
    FullscreenModal,
    BarAnchored,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LayerPlacement {
    kind: PlacementKind,
    anchor_top: bool,
    anchor_bottom: bool,
    anchor_left: bool,
    anchor_right: bool,
    margin_top: i32,
    margin_bottom: i32,
    margin_left: i32,
    margin_right: i32,
    exclusive_zone: i32,
    resizable: bool,
    global_x: i32,
    global_y: i32,
}

fn resolve_layer_placement(
    view_name: &str,
    anchor: &PopupAnchor,
    mon: MonitorGeom,
    cursor: (i32, i32),
    size: PopupSize,
    preserved_safe_zone: Option<(i32, i32)>,
) -> LayerPlacement {
    if is_modal_view(view_name) {
        return LayerPlacement {
            kind: PlacementKind::FullscreenModal,
            anchor_top: true,
            anchor_bottom: true,
            anchor_left: true,
            anchor_right: true,
            margin_top: 0,
            margin_bottom: 0,
            margin_left: 0,
            margin_right: 0,
            exclusive_zone: -1,
            resizable: true,
            global_x: mon.x,
            global_y: mon.y,
        };
    }

    let (cx, cy) = cursor;
    match anchor.edge {
        PopupEdge::Top | PopupEdge::Bottom => {
            let preserved_margin = preserved_safe_zone.map(|(sz_x, _)| sz_x - mon.x);
            let margin_left =
                compute_popup_margin_left(mon.w, size.w, mon.x, cx, anchor.x, preserved_margin);
            let is_top = anchor.edge == PopupEdge::Top;
            let win_global_y = compute_popup_global_y(mon.y, mon.h, size.h, anchor.edge);
            LayerPlacement {
                kind: PlacementKind::BarAnchored,
                anchor_top: is_top,
                anchor_bottom: !is_top,
                anchor_left: true,
                anchor_right: false,
                margin_top: if is_top { 4 } else { 0 },
                margin_bottom: if is_top { 0 } else { 4 },
                margin_left,
                margin_right: 0,
                exclusive_zone: 0,
                resizable: false,
                global_x: mon.x + margin_left,
                global_y: win_global_y,
            }
        }
        PopupEdge::Left | PopupEdge::Right => {
            let preserved_margin = preserved_safe_zone.map(|(_, sz_y)| sz_y - mon.y);
            let margin_top =
                compute_popup_margin_top(mon.h, size.h, mon.y, cy, anchor.y, preserved_margin);
            let is_left = anchor.edge == PopupEdge::Left;
            let win_global_x = compute_popup_global_x(mon.x, mon.w, size.w, anchor.edge);
            LayerPlacement {
                kind: PlacementKind::BarAnchored,
                anchor_top: true,
                anchor_bottom: false,
                anchor_left: is_left,
                anchor_right: !is_left,
                margin_top,
                margin_bottom: 0,
                margin_left: if is_left { 4 } else { 0 },
                margin_right: if is_left { 0 } else { 4 },
                exclusive_zone: 0,
                resizable: false,
                global_x: win_global_x,
                global_y: mon.y + margin_top,
            }
        }
    }
}

fn parse_hyprland_monitor_geometry(mon: &Value) -> (i32, i32, i32, i32, String) {
    let mx = mon.get("x").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let my = mon.get("y").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
    let scale = mon.get("scale").and_then(|v| v.as_f64()).unwrap_or(1.0).max(0.1);
    let mut mw = (mon.get("width").and_then(|v| v.as_f64()).unwrap_or(1920.0) / scale).round() as i32;
    let mut mh = (mon.get("height").and_then(|v| v.as_f64()).unwrap_or(1080.0) / scale).round() as i32;
    let transform = mon.get("transform").and_then(|v| v.as_i64()).unwrap_or(0);
    if transform % 2 != 0 {
        std::mem::swap(&mut mw, &mut mh);
    }
    let name = mon.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    (mx, my, mw, mh, name)
}

fn get_focused_monitor_geometry() -> Option<(i32, i32, i32, i32, String)> {
    let monitors = inerium_tools::ipc::hyprland::query_json::<Vec<Value>>("monitors").ok()?;
    let focused = monitors
        .iter()
        .find(|m| m.get("focused").and_then(|v| v.as_bool()).unwrap_or(false))
        .or_else(|| monitors.first())?;
    Some(parse_hyprland_monitor_geometry(focused))
}

fn parse_popup_edge(val: &str) -> Option<PopupEdge> {
    if val.eq_ignore_ascii_case("top") {
        Some(PopupEdge::Top)
    } else if val.eq_ignore_ascii_case("bottom") {
        Some(PopupEdge::Bottom)
    } else if val.eq_ignore_ascii_case("left") {
        Some(PopupEdge::Left)
    } else if val.eq_ignore_ascii_case("right") {
        Some(PopupEdge::Right)
    } else {
        None
    }
}

fn parse_popup_command(cmd: &str) -> (String, PopupAnchor) {
    let mut parts = cmd.split_whitespace();
    let first = parts.next().unwrap_or("control").to_lowercase();
    let view = match first.as_str() {
        "launcher" => {
            let mut mode_view = "launcher:drun".to_string();
            let mut consumed_sub = false;
            if let Some(next_tok) = parts.clone().next()
                && !next_tok.starts_with("--")
                && let Some(mode) = views::launcher::LauncherMode::parse_mode(next_tok)
            {
                mode_view = mode.as_view_name().to_string();
                consumed_sub = true;
            }
            if consumed_sub {
                parts.next();
            }
            mode_view
        }
        "drun" => "launcher:drun".to_string(),
        "window" => "launcher:window".to_string(),
        "clipboard" => "launcher:clipboard".to_string(),
        "clipboard-images" => "launcher:clipboard-images".to_string(),
        other => other.to_string(),
    };
    let mut anchor = PopupAnchor::default();

    while let Some(tok) = parts.next() {
        if let Some(val) = tok.strip_prefix("--x=") {
            if let Ok(x) = val.parse::<i32>() {
                anchor.x = Some(x);
            }
        } else if tok == "--x" {
            if let Some(val) = parts.next()
                && let Ok(x) = val.parse::<i32>()
            {
                anchor.x = Some(x);
            }
        } else if let Some(val) = tok.strip_prefix("--y=") {
            if let Ok(y) = val.parse::<i32>() {
                anchor.y = Some(y);
            }
        } else if tok == "--y" {
            if let Some(val) = parts.next()
                && let Ok(y) = val.parse::<i32>()
            {
                anchor.y = Some(y);
            }
        } else if let Some(val) = tok.strip_prefix("--monitor=") {
            if !val.is_empty() {
                anchor.monitor = Some(val.to_string());
            }
        } else if tok == "--monitor" {
            if let Some(val) = parts.next()
                && !val.is_empty()
            {
                anchor.monitor = Some(val.to_string());
            }
        } else if let Some(val) = tok.strip_prefix("--edge=") {
            if let Some(edge) = parse_popup_edge(val) {
                anchor.edge = edge;
            }
        } else if tok == "--edge"
            && let Some(val) = parts.next()
            && let Some(edge) = parse_popup_edge(val)
        {
            anchor.edge = edge;
        }
    }

    (view, anchor)
}

fn compute_popup_axis_margin(
    monitor_len: i32,
    popup_len: i32,
    monitor_origin: i32,
    cursor_pos: i32,
    anchor_pos: Option<i32>,
    preserved_margin: Option<i32>,
) -> i32 {
    let max_margin = (monitor_len - popup_len - 8).max(8);
    if let Some(preserved) = preserved_margin {
        preserved.clamp(8, max_margin)
    } else if let Some(local_pos) = anchor_pos {
        (local_pos - popup_len / 2).clamp(8, max_margin)
    } else {
        let rel_pos = cursor_pos - monitor_origin;
        if rel_pos > (monitor_len * 3 / 4) {
            max_margin
        } else {
            (rel_pos - (popup_len / 2)).clamp(8, max_margin)
        }
    }
}

fn compute_popup_margin_left(
    mw: i32,
    req_w: i32,
    mx: i32,
    cx: i32,
    anchor_x: Option<i32>,
    preserved_margin: Option<i32>,
) -> i32 {
    compute_popup_axis_margin(mw, req_w, mx, cx, anchor_x, preserved_margin)
}

fn compute_popup_margin_top(
    mh: i32,
    effective_h: i32,
    my: i32,
    cy: i32,
    anchor_y: Option<i32>,
    preserved_margin: Option<i32>,
) -> i32 {
    compute_popup_axis_margin(mh, effective_h, my, cy, anchor_y, preserved_margin)
}

fn compute_popup_global_y(my: i32, mh: i32, effective_h: i32, edge: PopupEdge) -> i32 {
    match edge {
        PopupEdge::Top => my + 40,
        PopupEdge::Bottom => my + mh - 40 - effective_h,
        PopupEdge::Left | PopupEdge::Right => my,
    }
}

fn compute_popup_global_x(mx: i32, mw: i32, req_w: i32, edge: PopupEdge) -> i32 {
    match edge {
        PopupEdge::Left => mx + 40,
        PopupEdge::Right => mx + mw - 40 - req_w,
        PopupEdge::Top | PopupEdge::Bottom => mx,
    }
}

#[allow(clippy::too_many_arguments)]
fn compute_safe_zone_bounds(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pad: i32,
    mx: i32,
    my: i32,
    mw: i32,
    mh: i32,
    edge: PopupEdge,
) -> (i32, i32, i32, i32) {
    match edge {
        PopupEdge::Top => (x - pad, x + w + pad, (y - pad - 40).min(my), y + h + pad),
        PopupEdge::Bottom => (x - pad, x + w + pad, y - pad, (y + h + pad + 40).max(my + mh)),
        PopupEdge::Left => ((x - pad - 40).min(mx), x + w + pad, y - pad, y + h + pad),
        PopupEdge::Right => (x - pad, (x + w + pad + 40).max(mx + mw), y - pad, y + h + pad),
    }
}

struct SafeZone {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pad: i32,
    opened_at: std::time::Instant,
    has_entered: bool,
    mx: i32,
    my: i32,
    mw: i32,
    mh: i32,
    edge: PopupEdge,
    outside_since: Option<std::time::Instant>,
}

struct AppState {
    app: Option<Application>,
    window: Option<ApplicationWindow>,
    osd: Option<views::osd::OsdSlot>,
    osd_gen: u64,
    cc_tx: Option<async_channel::Sender<views::control_center::ControlCenterMsg>>,
    current_view: String,
    is_visible: bool,
    safe_zone: Option<SafeZone>,
    active_anchor: PopupAnchor,
    session_id: u64,
    modal_dialog_count: usize,
    css_provider: Option<CssProvider>,
    launcher_monitors: Vec<gio::FileMonitor>,
}

thread_local! {
    static STATE: RefCell<AppState> = const { RefCell::new(AppState {
        app: None,
        window: None,
        osd: None,
        osd_gen: 0,
        cc_tx: None,
        current_view: String::new(),
        is_visible: false,
        safe_zone: None,
        active_anchor: PopupAnchor {
            x: None,
            y: None,
            monitor: None,
            edge: PopupEdge::Top,
        },
        session_id: 0,
        modal_dialog_count: 0,
        css_provider: None,
        launcher_monitors: Vec::new(),
    }) };
}

pub fn notify_control_center(msg: views::control_center::ControlCenterMsg) {
    let tx = STATE.with(|s| {
        let st = s.borrow();
        if st.is_visible && st.current_view == "control" {
            st.cc_tx.clone()
        } else {
            None
        }
    });
    if let Some(tx) = tx {
        let _ = tx.try_send(msg);
    }
}

pub fn spawn_inerium_settings(tab: Option<&str>) {
    let mut uwsm_cmd = std::process::Command::new("uwsm");
    uwsm_cmd.args(["app", "--", "inerium-settings"]);
    if let Some(t) = tab {
        uwsm_cmd.args(["--tab", t]);
    }
    if hw::spawn_reaped(uwsm_cmd).is_err() {
        let mut direct_cmd = std::process::Command::new("inerium-settings");
        if let Some(t) = tab {
            direct_cmd.args(["--tab", t]);
        }
        if let Err(e) = hw::spawn_reaped(direct_cmd) {
            eprintln!("[inerium-shell] failed to spawn inerium-settings: {e}");
        }
    }
}

pub fn set_modal_dialog_active(active: bool) {
    STATE.with(|s| {
        let mut st = s.borrow_mut();
        if active {
            st.modal_dialog_count += 1;
        } else {
            st.modal_dialog_count = st.modal_dialog_count.saturating_sub(1);
        }
    });
}

static CMD_QUEUE: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn main() {
    let args: Vec<String> = env::args().collect();

    // Client mode: if passed a command and not --daemon, send to daemon socket and exit
    if let Some(rest) = args.get(1..)
        && !rest.is_empty()
        && rest.first().is_some_and(|a| a != "--daemon")
    {
        let sock = get_sock_path();
        if let Ok(mut stream) = UnixStream::connect(&sock) {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
            let msg = format!("{}\n", rest.join(" "));
            let _ = stream.write_all(msg.as_bytes());
            let mut buf = [0u8; 16];
            let _ = stream.read(&mut buf);
            return;
        }
    }

    // Daemon mode: check if already running before initializing GTK Application
    let sock_path = get_sock_path();
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            eprintln!("inerium-shell daemon is already running on {}", sock_path.display());
            std::process::exit(0);
        }
        let _ = fs::remove_file(&sock_path);
    }

    // Start GTK layer-shell application
    // Isolate shell styling from external GTK_THEME overrides
    unsafe { env::remove_var("GTK_THEME"); }

    let app = Application::builder()
        .application_id("org.inerium.shell")
        .build();

    app.connect_startup(move |app| {
        let cur_theme = theme::detect_theme();
        if let Some(settings) = gtk4::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(cur_theme == theme::ThemeMode::Dark);
        }
        // Load global Inerium CSS with priority above USER to guarantee pristine styling
        let provider = CssProvider::new();
        provider.load_from_data(&theme::get_theme_css(cur_theme));
        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_USER + 100,
            );
        }

        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.app = Some(app.clone());
            st.css_provider = Some(provider);
        });
    });

    app.connect_activate(move |app| {
        static ACTIVATED: AtomicBool = AtomicBool::new(false);
        if ACTIVATED.swap(true, Ordering::SeqCst) {
            return;
        }

        let guard = app.hold();
        Box::leak(Box::new(guard)); // Keep daemon held permanently

        // Initialize Night Light state/schedule and sync every 5s (fast minute-boundary response)
        hw::night_light::init_on_startup();
        views::control_center::warmup_cli_state();
        views::launcher::warmup_index();
        let launcher_monitors = views::launcher::start_desktop_monitors();
        STATE.with(|s| {
            s.borrow_mut().launcher_monitors = launcher_monitors;
        });
        let osd_rx = views::osd::init_osd_worker();
        views::osd_watchers::start_watchers();
        glib::spawn_future_local(async move {
            while let Ok(payload) = osd_rx.recv().await {
                show_or_update_osd(payload);
            }
        });
        glib::timeout_add_seconds_local(5, || {
            if let Some(cfg) = hw::night_light::sync_schedule_tick() {
                notify_control_center(
                    views::control_center::ControlCenterMsg::NightLightStateUpdated(cfg),
                );
            }
            glib::ControlFlow::Continue
        });

        // One-time per-session notification when persisted state_version is outdated
        thread::spawn(|| {
            let cur = inerium_tools::tools::init::read_state_version(
                &inerium_tools::tools::init::state_dir(),
            )
            .unwrap_or(0);
            if cur < inerium_tools::tools::init::CURRENT_STATE_VERSION {
                let marker_dir = inerium_tools::sys::runtime_dir().join("inerium");
                let _ = fs::create_dir_all(&marker_dir);
                let marker = marker_dir.join(format!(
                    "state-version-notified-{}",
                    inerium_tools::tools::init::CURRENT_STATE_VERSION
                ));
                if fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&marker)
                    .is_ok()
                {
                    let summary = inerium_i18n::tr(
                        "Inerium state migration available",
                        "Доступна миграция состояния Inerium",
                    );
                    let body = inerium_i18n::tr(
                        "Run `inerium check --fix` in terminal to update configuration state.",
                        "Запустите `inerium check --fix` в терминале для обновления состояния конфигурации.",
                    );
                    let _ = std::process::Command::new("notify-send")
                        .args(["-a", "Inerium Shell", "-i", "preferences-system", summary, body])
                        .status();
                }
            }
        });

        // Watch ~/.config directory for locale.conf changes (resilient to atomic fs::rename & inode recreation)
        if let Some(home) = env::var_os("HOME") {
            let config_dir = PathBuf::from(home).join(".config");
            let gdir = gio::File::for_path(&config_dir);
            if let Ok(monitor) = gdir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
                monitor.connect_changed(|_, file, other_file, event| {
                    let is_target = file.basename().is_some_and(|b| b == Path::new("locale.conf"))
                        || other_file
                            .as_ref()
                            .and_then(|f| f.basename())
                            .is_some_and(|b| b == Path::new("locale.conf"));

                    if is_target
                        && matches!(
                            event,
                            gio::FileMonitorEvent::ChangesDoneHint
                                | gio::FileMonitorEvent::Created
                                | gio::FileMonitorEvent::MovedIn
                                | gio::FileMonitorEvent::Renamed
                                | gio::FileMonitorEvent::Changed
                        )
                    {
                        let old_lang = inerium_i18n::Lang::get();
                        inerium_i18n::Lang::reinit();
                        let new_lang = inerium_i18n::Lang::get();
                        if old_lang != new_lang {
                            views::launcher::refresh_index_async();
                            let (is_vis, cur) = STATE.with(|s| {
                                let st = s.borrow();
                                (st.is_visible && !st.current_view.is_empty(), st.current_view.clone())
                            });
                            if is_vis {
                                show_view_and_cleanup(&cur, None, true);
                            }
                        }
                    }
                });
                Box::leak(Box::new(monitor));
            }
        }

        let sock_path = get_sock_path();

        // Start Unix domain socket listener thread
        thread::spawn(move || {
            let listener = match UnixListener::bind(&sock_path) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("Failed to bind socket: {}", e);
                    return;
                }
            };

            for mut s in listener.incoming().flatten() {
                let timeout = Some(Duration::from_secs(2));
                let _ = s.set_read_timeout(timeout);
                let _ = s.set_write_timeout(timeout);
                let mut reader = BufReader::new(&mut s);
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() {
                    let cmd = line.trim().to_string();
                    if let Ok(mut q) = CMD_QUEUE.lock() {
                        q.push(cmd);
                    }

                    glib::MainContext::default().invoke(|| {
                        let cmds: Vec<String> = if let Ok(mut q) = CMD_QUEUE.lock() {
                            q.drain(..).collect()
                        } else {
                            Vec::new()
                        };

                        for c in cmds {
                            handle_command(&c);
                        }
                    });

                    let _ = s.write_all(b"OK\n");
                }
            }
        });
    });

    app.run_with_args(&["inerium-shell"]);
}

fn cleanup_displaced(win: Option<ApplicationWindow>) {
    if let Some(w) = win {
        w.close();
    }
}

fn hide_window(state: &mut AppState) -> Option<ApplicationWindow> {
    let win = state.window.take();
    state.cc_tx = None;
    state.is_visible = false;
    state.current_view.clear();
    state.safe_zone = None;
    state.active_anchor = PopupAnchor::default();
    state.modal_dialog_count = 0;
    win
}

fn hide_window_and_cleanup() {
    let w = STATE.with(|s| hide_window(&mut s.borrow_mut()));
    cleanup_displaced(w);
}

fn show_view_and_cleanup(
    view_name: &str,
    anchor: Option<PopupAnchor>,
    preserve_position: bool,
) {
    let w = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.current_view = view_name.to_string();
        show_view(&mut st, view_name, anchor, preserve_position)
    });
    cleanup_displaced(w);
}

fn show_or_update_osd(payload: views::osd::OsdPayload) {
    let (current_gen, displaced_osd) = STATE.with(|s| {
        let mut st = s.borrow_mut();
        st.osd_gen = st.osd_gen.wrapping_add(1);
        let current_gen = st.osd_gen;

        if let Some(ref slot) = st.osd
            && slot.can_update_in_place(&payload)
        {
            slot.update(&payload);
            return (current_gen, None);
        }

        let old_osd = st.osd.take().map(views::osd::OsdSlot::into_window);
        if let Some(ref app) = st.app {
            let slot = views::osd::OsdSlot::create(app, &payload);
            st.osd = Some(slot);
        }
        (current_gen, old_osd)
    });

    cleanup_displaced(displaced_osd);

    glib::timeout_add_local_once(Duration::from_millis(1200), move || {
        let win_to_close = STATE.with(|s| {
            let mut st = s.borrow_mut();
            if st.osd_gen == current_gen {
                st.osd.take().map(views::osd::OsdSlot::into_window)
            } else {
                None
            }
        });
        cleanup_displaced(win_to_close);
    });
}

fn is_supported_popup_view(view: &str) -> bool {
    matches!(
        view,
        "control" | "audio" | "bluetooth" | "network" | "media" | "notifications" | "power"
    ) || views::launcher::LauncherMode::parse_mode(view).is_some()
}

fn handle_command(cmd: &str) {
    if cmd.trim().is_empty() {
        return;
    }
    let parts: Vec<&str> = cmd.split_whitespace().collect();
    let target = parts.first().copied().unwrap_or("control").to_lowercase();

    if target == "osd" {
        match inerium_tools::tools::osd::parse_osd_socket_line(cmd) {
            Ok(osd_cmd) => views::osd::dispatch_command(osd_cmd),
            Err(e) => log_debug!("invalid osd command '{cmd}': {e}"),
        }
        return;
    }

    if target == "close" {
        hide_window_and_cleanup();
        return;
    }

    if target == "night-light-sync" {
        let cfg = hw::night_light::sync_from_disk();
        notify_control_center(views::control_center::ControlCenterMsg::NightLightStateUpdated(cfg));
        return;
    }

    if target == "reload-config" {
        let should_reload = STATE.with(|s| {
            let st = s.borrow();
            st.is_visible && st.current_view == "control"
        });
        if should_reload {
            show_view_and_cleanup("control", None, true);
        }
        return;
    }

    if target == "reload-appearance" {
        let (tx, rx) = async_channel::bounded::<String>(1);
        std::thread::spawn(move || {
            let mode = theme::detect_theme();
            let css = theme::get_theme_css(mode);
            let _ = tx.send_blocking(css);
        });
        glib::spawn_future_local(async move {
            if let Ok(css) = rx.recv().await {
                let provider = STATE.with(|s| s.borrow().css_provider.clone());
                if let Some(provider) = provider {
                    provider.load_from_data(&css);
                }
            }
        });
        return;
    }

    if target == "theme" && parts.len() > 1 {
        let mode = if parts.get(1).map(|s| *s == "light").unwrap_or(false) {
            theme::ThemeMode::Light
        } else if parts.get(1).map(|s| *s == "dark").unwrap_or(false) {
            theme::ThemeMode::Dark
        } else {
            theme::detect_theme()
        };
        if let Some(settings) = gtk4::Settings::default() {
            settings.set_gtk_application_prefer_dark_theme(mode == theme::ThemeMode::Dark);
        }
        let (is_vis, cur_view) = STATE.with(|s| {
            let state = s.borrow();
            if let Some(provider) = &state.css_provider {
                provider.load_from_data(&theme::get_theme_css(mode));
            }
            (state.is_visible, state.current_view.clone())
        });
        if is_vis && !cur_view.is_empty() {
            show_view_and_cleanup(&cur_view, None, true);
        }
        return;
    }

    if matches!(
        target.as_str(),
        "appearance" | "appearance:night-light" | "wallpaper" | "themes" | "theme"
    ) {
        hide_window_and_cleanup();
        spawn_inerium_settings(Some("appearance"));
        return;
    }

    if target == "settings" {
        hide_window_and_cleanup();
        spawn_inerium_settings(None);
        return;
    }

    let (target, anchor) = parse_popup_command(cmd);
    if !is_supported_popup_view(&target) {
        log_debug!("ignoring unknown popup command: '{cmd}'");
        return;
    }

    let should_hide = STATE.with(|s| {
        let state = s.borrow();
        state.is_visible
            && (state.current_view == target
                || (target == "control" && !is_modal_view(&state.current_view)))
    });

    if should_hide {
        hide_window_and_cleanup();
        return;
    }

    show_view_and_cleanup(&target, Some(anchor), false);
}

fn show_view(
    state: &mut AppState,
    view_name: &str,
    anchor: Option<PopupAnchor>,
    preserve_position: bool,
) -> Option<ApplicationWindow> {
    let old_win = state.window.take();
    state.cc_tx = None;

    if !preserve_position {
        state.modal_dialog_count = 0;
        state.active_anchor = anchor.unwrap_or_default();
    } else if let Some(a) = anchor {
        state.active_anchor = a;
    }
    let active_anchor = state.active_anchor.clone();

    let app = match state.app.as_ref() {
        Some(a) => a.clone(),
        None => return old_win,
    };

    let (cx, cy, mut mx, mut my, mut mw, mut mh, mut m_name) = get_cursor_and_monitor();
    if is_launcher_view(view_name) {
        if let Some((fmx, fmy, fmw, fmh, fm_name)) = get_focused_monitor_geometry() {
            mx = fmx;
            my = fmy;
            mw = fmw;
            mh = fmh;
            m_name = fm_name;
        }
    } else if let Some(ref target_mon) = active_anchor.monitor
        && target_mon != &m_name
        && let Ok(monitors) = inerium_tools::ipc::hyprland::query_json::<Vec<Value>>("monitors")
    {
        for mon in monitors {
            if mon.get("name").and_then(|v| v.as_str()) == Some(target_mon.as_str()) {
                (mx, my, mw, mh, m_name) = parse_hyprland_monitor_geometry(&mon);
                break;
            }
        }
    }
    log_debug!("show_view: view={}, m_name={}, cx={}, cy={}, mx={}, my={}, mw={}, mh={}", view_name, m_name, cx, cy, mx, my, mw, mh);

    let win = ApplicationWindow::builder()
        .application(&app)
        .css_classes(["popup-window"])
        .build();

    win.init_layer_shell();
    if view_name == "power" {
        win.set_namespace(Some("inerium-power"));
        win.add_css_class("power-window");
    } else if views::launcher::LauncherMode::parse_mode(view_name).is_some() {
        win.set_namespace(Some("inerium-launcher"));
        win.add_css_class("launcher-window");
    } else {
        win.set_namespace(Some("org.inerium.popups.daemon"));
    }
    win.set_layer(Layer::Overlay);

    // Assign window to the active GdkMonitor
    if let Some(display) = gdk4::Display::default() {
        let gdk_mons = display.monitors();
        for i in 0..gdk_mons.n_items() {
            if let Some(m) = gdk_mons.item(i).and_downcast::<gdk4::Monitor>()
                && m.connector().as_deref() == Some(&m_name) {
                    win.set_monitor(Some(&m));
                    break;
                }
        }
    }

    // Attach Escape key controller
    let key_ctrl = EventControllerKey::new();
    key_ctrl.connect_key_pressed(|_, key, _, _| {
        if key == Key::Escape {
            hide_window_and_cleanup();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(key_ctrl);

    let nav_cb = move |next_view: &str| {
        show_view_and_cleanup(next_view, None, true);
    };

    let close_cb = move || {
        hide_window_and_cleanup();
    };

    let (child, req_w, req_h) = match view_name {
        "audio" => views::audio::build_audio_view(nav_cb, close_cb),
        "bluetooth" => views::bluetooth::build_bluetooth_view(nav_cb, close_cb),
        "network" => views::network::build_network_view(nav_cb, close_cb),
        "media" => views::media::build_media_view(nav_cb, close_cb),
        "notifications" => views::notifications::build_notifications_view(nav_cb, close_cb),
        "power" => views::power::build_power_menu(close_cb),
        _ if views::launcher::LauncherMode::parse_mode(view_name).is_some() => {
            let mode = views::launcher::LauncherMode::parse_mode(view_name)
                .unwrap_or(views::launcher::LauncherMode::Drun);
            views::launcher::ui::build_launcher_view(mode, close_cb)
        }
        _ => {
            let (c, w, h, cc_tx) = views::control_center::build_control_center(nav_cb, close_cb);
            state.cc_tx = Some(cc_tx);
            (c, w, h)
        }
    };

    let max_h = mh - 44;
    let effective_h = req_h.min(max_h);

    let preserved_safe_zone = if preserve_position && state.is_visible {
        state.safe_zone.as_ref().map(|sz| (sz.x, sz.y))
    } else {
        None
    };
    let placement = resolve_layer_placement(
        view_name,
        &active_anchor,
        MonitorGeom {
            x: mx,
            y: my,
            w: mw,
            h: mh,
        },
        (cx, cy),
        PopupSize {
            w: req_w,
            h: effective_h,
        },
        preserved_safe_zone,
    );

    match placement.kind {
        PlacementKind::FullscreenModal => {
            child.set_size_request(-1, -1);
            win.set_size_request(-1, -1);
            win.set_default_size(-1, -1);
            win.set_resizable(placement.resizable);
            win.set_keyboard_mode(KeyboardMode::Exclusive);
            win.set_exclusive_zone(placement.exclusive_zone);
        }
        PlacementKind::BarAnchored => {
            child.set_size_request(req_w, effective_h);
            win.set_size_request(req_w, effective_h);
            win.set_default_size(req_w, effective_h);
            win.set_resizable(placement.resizable);
            win.set_keyboard_mode(KeyboardMode::OnDemand);
            win.set_exclusive_zone(placement.exclusive_zone);
        }
    }

    win.set_anchor(Edge::Top, placement.anchor_top);
    win.set_anchor(Edge::Bottom, placement.anchor_bottom);
    win.set_anchor(Edge::Left, placement.anchor_left);
    win.set_anchor(Edge::Right, placement.anchor_right);
    win.set_margin(Edge::Top, placement.margin_top);
    win.set_margin(Edge::Bottom, placement.margin_bottom);
    win.set_margin(Edge::Left, placement.margin_left);
    win.set_margin(Edge::Right, placement.margin_right);
    win.set_child(Some(&child));

    let (win_global_x, win_global_y) = (placement.global_x, placement.global_y);

    let pad = 65;
    let (x_min_init, x_max_init, y_min_init, y_max_init) = compute_safe_zone_bounds(
        win_global_x,
        win_global_y,
        req_w,
        effective_h,
        pad,
        mx,
        my,
        mw,
        mh,
        active_anchor.edge,
    );
    let init_inside = cx >= x_min_init && cx <= x_max_init && cy >= y_min_init && cy <= y_max_init;

    state.session_id = state.session_id.wrapping_add(1);
    let current_session = state.session_id;

    state.safe_zone = Some(SafeZone {
        x: win_global_x,
        y: win_global_y,
        w: req_w,
        h: effective_h,
        pad,
        opened_at: std::time::Instant::now(),
        has_entered: init_inside,
        mx,
        my,
        mw,
        mh,
        edge: active_anchor.edge,
        outside_since: None,
    });

    win.present();
    state.window = Some(win);
    state.is_visible = true;

    // Start Safe Zone watcher timer (runs only while is_visible and session matches)
    if !is_modal_view(view_name) {
        glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
            let res = STATE.with(|s| {
                let mut st = s.borrow_mut();
                if !st.is_visible || st.session_id != current_session {
                    return (glib::ControlFlow::Break, None);
                }

                let (alloc_w, alloc_h) = if let Some(ref w) = st.window {
                    (w.allocated_width(), w.allocated_height())
                } else {
                    (0, 0)
                };

                let is_modal = st.modal_dialog_count > 0;

                if let Some(ref mut sz) = st.safe_zone {
                    if alloc_w > 50 {
                        sz.w = alloc_w;
                    }
                    if alloc_h > 50 {
                        sz.h = alloc_h;
                    }

                    let (cx, cy) = get_cursor_pos();

                    // If cursor moved to a different monitor, allow closing even if modal_dialog_active was set
                    let cursor_on_other_monitor = cx < sz.mx || cx >= sz.mx + sz.mw || cy < sz.my || cy >= sz.my + sz.mh;
                    if is_modal && !cursor_on_other_monitor {
                        return (glib::ControlFlow::Continue, None);
                    }

                    let (x_min, x_max, y_min, y_max) = compute_safe_zone_bounds(
                        sz.x, sz.y, sz.w, sz.h, sz.pad, sz.mx, sz.my, sz.mw, sz.mh, sz.edge,
                    );

                    let is_inside = cx >= x_min && cx <= x_max && cy >= y_min && cy <= y_max;

                    if is_inside {
                        sz.has_entered = true;
                        sz.outside_since = None;
                    } else if sz.has_entered && sz.opened_at.elapsed() > std::time::Duration::from_millis(250) {
                        let since = sz.outside_since.get_or_insert_with(std::time::Instant::now);
                        if since.elapsed() > std::time::Duration::from_millis(180) {
                            log_debug!("SafeZone closed: cx={}, cy={}, bounds=[{}, {}]x[{}, {}]", cx, cy, x_min, x_max, y_min, y_max);
                            let w = hide_window(&mut st);
                            return (glib::ControlFlow::Break, w);
                        }
                    }
                }

                (glib::ControlFlow::Continue, None)
            });

            if let Some(w) = res.1 {
                cleanup_displaced(Some(w));
            }
            res.0
        });
    }

    old_win
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_and_power_use_fullscreen_modal_ignoring_bar_anchors() {
        let mon = MonitorGeom {
            x: 1536,
            y: 0,
            w: 1920,
            h: 1080,
        };
        let size = PopupSize { w: 620, h: 460 };
        for mode in [
            "launcher:drun",
            "launcher:window",
            "launcher:clipboard",
            "launcher:clipboard-images",
            "power",
        ] {
            for edge in [
                PopupEdge::Top,
                PopupEdge::Bottom,
                PopupEdge::Left,
                PopupEdge::Right,
            ] {
                let anchor = PopupAnchor {
                    x: Some(42),
                    y: Some(120),
                    monitor: Some("DP-1".to_string()),
                    edge,
                };
                let p = resolve_layer_placement(
                    mode,
                    &anchor,
                    mon,
                    (1600, 20),
                    size,
                    Some((1550, 40)),
                );
                assert_eq!(p.kind, PlacementKind::FullscreenModal);
                assert!(p.anchor_top && p.anchor_bottom && p.anchor_left && p.anchor_right);
                assert_eq!(
                    (p.margin_top, p.margin_bottom, p.margin_left, p.margin_right),
                    (0, 0, 0, 0)
                );
                assert_eq!(p.exclusive_zone, -1);
                assert!(p.resizable);
                assert_eq!((p.global_x, p.global_y), (1536, 0));
            }
        }
    }

    #[test]
    fn switching_launcher_control_power_audio_resets_state_every_time() {
        let mon = MonitorGeom {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        };

        let launcher = resolve_layer_placement(
            "launcher:drun",
            &PopupAnchor {
                x: Some(100),
                y: None,
                monitor: None,
                edge: PopupEdge::Top,
            },
            mon,
            (100, 20),
            PopupSize { w: 620, h: 460 },
            None,
        );
        assert_eq!(launcher.kind, PlacementKind::FullscreenModal);
        assert_eq!(launcher.exclusive_zone, -1);
        assert!(launcher.resizable);

        let control = resolve_layer_placement(
            "control",
            &PopupAnchor {
                x: Some(500),
                y: None,
                monitor: None,
                edge: PopupEdge::Top,
            },
            mon,
            (500, 20),
            PopupSize { w: 380, h: 500 },
            None,
        );
        assert_eq!(control.kind, PlacementKind::BarAnchored);
        assert!(control.anchor_top && !control.anchor_bottom && control.anchor_left && !control.anchor_right);
        assert_eq!((control.margin_top, control.margin_bottom, control.margin_right), (4, 0, 0));
        assert_eq!(control.margin_left, 500 - 190);
        assert_eq!(control.exclusive_zone, 0);
        assert!(!control.resizable);

        let power = resolve_layer_placement(
            "power",
            &PopupAnchor::default(),
            mon,
            (960, 540),
            PopupSize { w: 840, h: 300 },
            None,
        );
        assert_eq!(power.kind, PlacementKind::FullscreenModal);
        assert!(power.anchor_top && power.anchor_bottom && power.anchor_left && power.anchor_right);
        assert_eq!((power.margin_top, power.margin_bottom, power.margin_left, power.margin_right), (0, 0, 0, 0));
        assert_eq!(power.exclusive_zone, -1);
        assert!(power.resizable);

        let audio = resolve_layer_placement(
            "audio",
            &PopupAnchor {
                x: None,
                y: Some(400),
                monitor: None,
                edge: PopupEdge::Right,
            },
            mon,
            (1900, 400),
            PopupSize { w: 380, h: 400 },
            None,
        );
        assert_eq!(audio.kind, PlacementKind::BarAnchored);
        assert!(audio.anchor_top && !audio.anchor_bottom && !audio.anchor_left && audio.anchor_right);
        assert_eq!((audio.margin_left, audio.margin_right, audio.margin_bottom), (0, 4, 0));
        assert_eq!(audio.margin_top, 400 - 200);
        assert_eq!(audio.exclusive_zone, 0);
        assert!(!audio.resizable);
    }

    #[test]
    fn parse_popup_command_handles_defaults_flags_and_invalid_tokens() {
        assert_eq!(
            parse_popup_command(""),
            ("control".to_string(), PopupAnchor::default())
        );
        assert_eq!(
            parse_popup_command("  AUDIO  "),
            ("audio".to_string(), PopupAnchor::default())
        );
        assert_eq!(
            parse_popup_command("control --x 720 --monitor DP-1 --edge bottom"),
            (
                "control".to_string(),
                PopupAnchor {
                    x: Some(720),
                    y: None,
                    monitor: Some("DP-1".to_string()),
                    edge: PopupEdge::Bottom,
                }
            )
        );
        assert_eq!(
            parse_popup_command("Network --x=340 --monitor=eDP-1 --edge=TOP"),
            (
                "network".to_string(),
                PopupAnchor {
                    x: Some(340),
                    y: None,
                    monitor: Some("eDP-1".to_string()),
                    edge: PopupEdge::Top,
                }
            )
        );
        assert_eq!(
            parse_popup_command("audio --y 420 --edge left"),
            (
                "audio".to_string(),
                PopupAnchor {
                    x: None,
                    y: Some(420),
                    monitor: None,
                    edge: PopupEdge::Left,
                }
            )
        );
        assert_eq!(
            parse_popup_command("bluetooth --y=180 --edge=RIGHT"),
            (
                "bluetooth".to_string(),
                PopupAnchor {
                    x: None,
                    y: Some(180),
                    monitor: None,
                    edge: PopupEdge::Right,
                }
            )
        );
        assert_eq!(
            parse_popup_command("media --unknown foo --x=abc --edge=diagonal --monitor= --x"),
            ("media".to_string(), PopupAnchor::default())
        );
        assert_eq!(
            parse_popup_command("launcher"),
            ("launcher:drun".to_string(), PopupAnchor::default())
        );
        assert_eq!(
            parse_popup_command("launcher drun"),
            ("launcher:drun".to_string(), PopupAnchor::default())
        );
        assert_eq!(
            parse_popup_command("launcher window"),
            ("launcher:window".to_string(), PopupAnchor::default())
        );
        assert_eq!(
            parse_popup_command("launcher clipboard-images --monitor DP-1"),
            (
                "launcher:clipboard-images".to_string(),
                PopupAnchor {
                    x: None,
                    y: None,
                    monitor: Some("DP-1".to_string()),
                    edge: PopupEdge::Top,
                }
            )
        );
    }

    #[test]
    fn supported_popup_view_accepts_known_views_and_rejects_unknown() {
        for view in [
            "control",
            "audio",
            "bluetooth",
            "network",
            "media",
            "notifications",
            "power",
            "launcher:drun",
            "launcher:window",
            "launcher:clipboard",
            "launcher:clipboard-images",
        ] {
            assert!(is_supported_popup_view(view), "expected {view} to be supported");
        }

        for bad in ["", "unknown", "reload-future", "launcher", "osd", "close"] {
            assert!(!is_supported_popup_view(bad), "expected {bad} to be rejected");
        }
    }

    #[test]
    fn compute_popup_margin_left_respects_local_x_clamping_preserved_and_fallback() {
        // Secondary monitor at mx=1536, mw=1920, popup req_w=380 -> max_margin_left = 1532.
        // --x=700 is local to the monitor, so mx must NOT be subtracted.
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1600, Some(700), None),
            510
        );
        // Clamp at left edge (>= 8)
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1600, Some(10), None),
            8
        );
        // Clamp at right edge (<= max_margin_left)
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1600, Some(1910), None),
            1532
        );
        // Preserved margin overrides anchor_x and cursor fallback
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1600, Some(700), Some(900)),
            900
        );
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1600, Some(700), Some(2)),
            8
        );
        // Cursor fallback: right quarter snaps to max_margin_left, otherwise centered on rel_x
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1536 + 1600, None, None),
            1532
        );
        assert_eq!(
            compute_popup_margin_left(1920, 380, 1536, 1536 + 500, None, None),
            310
        );
    }

    #[test]
    fn compute_popup_global_y_and_safe_zone_bounds_for_top_and_bottom() {
        // Monitor offset mx=0, my=216, mw=1920, mh=1080, popup height=400
        let y_top = compute_popup_global_y(216, 1080, 400, PopupEdge::Top);
        assert_eq!(y_top, 256);
        assert_eq!(
            compute_safe_zone_bounds(100, y_top, 380, 400, 65, 0, 216, 1920, 1080, PopupEdge::Top),
            (35, 545, 151, 721)
        );

        let y_bottom = compute_popup_global_y(216, 1080, 400, PopupEdge::Bottom);
        assert_eq!(y_bottom, 856);
        assert_eq!(
            compute_safe_zone_bounds(
                100,
                y_bottom,
                380,
                400,
                65,
                0,
                216,
                1920,
                1080,
                PopupEdge::Bottom
            ),
            (35, 545, 791, 1361)
        );
    }

    #[test]
    fn compute_popup_margin_top_respects_local_y_clamping_preserved_and_fallback() {
        // Monitor at my=216, mh=1080, popup effective_h=400 -> max_margin_top = 672.
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 300, Some(500), None),
            300
        );
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 300, Some(10), None),
            8
        );
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 300, Some(1070), None),
            672
        );
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 300, Some(500), Some(450)),
            450
        );
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 300, Some(500), Some(2)),
            8
        );
        // Cursor fallback: bottom quarter snaps to max_margin_top, otherwise centered on rel_y
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 216 + 900, None, None),
            672
        );
        assert_eq!(
            compute_popup_margin_top(1080, 400, 216, 216 + 400, None, None),
            200
        );
    }

    #[test]
    fn compute_popup_global_x_and_safe_zone_bounds_for_left_and_right() {
        // Monitor offset mx=1536, mw=1920, my=0, mh=1080, popup req_w=380
        let x_left = compute_popup_global_x(1536, 1920, 380, PopupEdge::Left);
        assert_eq!(x_left, 1576);
        assert_eq!(
            compute_safe_zone_bounds(
                x_left,
                100,
                380,
                400,
                65,
                1536,
                0,
                1920,
                1080,
                PopupEdge::Left
            ),
            (1471, 2021, 35, 565)
        );

        let x_right = compute_popup_global_x(1536, 1920, 380, PopupEdge::Right);
        assert_eq!(x_right, 3036);
        assert_eq!(
            compute_safe_zone_bounds(
                x_right,
                100,
                380,
                400,
                65,
                1536,
                0,
                1920,
                1080,
                PopupEdge::Right
            ),
            (2971, 3521, 35, 565)
        );
    }
}
