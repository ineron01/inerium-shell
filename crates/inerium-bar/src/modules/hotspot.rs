use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick};
use inerium_i18n::Lang;

use crate::ipc;
use crate::modules::network::NetworkController;
use crate::monitors::BarWindowContext;

const POLL_NORMAL: Duration = Duration::from_millis(5000);
const POLL_PENDING: Duration = Duration::from_millis(1000);
const SPAWN_REFRESH_DELAY: Duration = Duration::from_millis(120);
const DYNAMIC_CLASSES: [&str; 5] = ["unavailable", "inactive", "starting", "stopping", "active"];

/// Current state of the Wi-Fi hotspot indicator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HotspotState {
    #[default]
    Unavailable,
    Inactive,
    Starting,
    Stopping,
    Active { ssid: String },
}

/// Pending transition parsed from `$XDG_RUNTIME_DIR/inerium-hotspot.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingKind {
    Starting,
    Stopping,
}

/// Checks whether `iw dev <iface> info` output indicates AP mode.
pub fn parse_iw_info_is_ap(iw_text: &str) -> bool {
    iw_text.lines().any(|l| l.trim() == "type AP")
}

/// Extracts the active SSID from `iw dev <iface> info` output.
pub fn parse_iw_info_ssid(iw_text: &str) -> Option<String> {
    for line in iw_text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ssid ") {
            let ssid = rest.trim();
            if !ssid.is_empty() {
                return Some(ssid.to_string());
            }
        }
    }
    None
}

/// Parses `$XDG_RUNTIME_DIR/inerium-hotspot.state` contents with TTL (45 s) and PID liveness checks.
pub fn parse_pending_state(
    content: &str,
    age_secs: Option<u64>,
    is_pid_alive: &dyn Fn(u32) -> bool,
) -> Option<PendingKind> {
    if age_secs.is_some_and(|s| s > 45) {
        return None;
    }

    if content.trim().is_empty() {
        return if age_secs.is_some_and(|s| s < 2) {
            Some(PendingKind::Starting)
        } else {
            None
        };
    }

    let mut lines = content.lines();
    let first = lines.next().unwrap_or("").trim();
    if let Ok(pid) = first.parse::<u32>() {
        if !is_pid_alive(pid) {
            return None;
        }
        let state_line = lines.next().unwrap_or("").trim();
        return match state_line {
            "starting" => Some(PendingKind::Starting),
            "stopping" => Some(PendingKind::Stopping),
            _ => None,
        };
    }

    match first {
        "starting" => Some(PendingKind::Starting),
        "stopping" => Some(PendingKind::Stopping),
        _ => None,
    }
}

/// Returns the Nerd Font glyph for `state` (empty when `Unavailable`).
pub fn format_hotspot_label(state: &HotspotState) -> &'static str {
    match state {
        HotspotState::Unavailable => "",
        HotspotState::Active { .. } | HotspotState::Starting => "󱜠",
        HotspotState::Inactive | HotspotState::Stopping => "󱜡",
    }
}

/// Returns the CSS state class name for `state`.
pub fn hotspot_css_class(state: &HotspotState) -> &'static str {
    match state {
        HotspotState::Unavailable => "unavailable",
        HotspotState::Inactive => "inactive",
        HotspotState::Starting => "starting",
        HotspotState::Stopping => "stopping",
        HotspotState::Active { .. } => "active",
    }
}

/// Formats a plain localized tooltip for `state` without Pango markup.
pub fn format_hotspot_tooltip(state: &HotspotState, lang: Lang) -> String {
    match state {
        HotspotState::Unavailable => String::new(),
        HotspotState::Active { ssid } => match lang {
            Lang::En => format!("Hotspot: Enabled\nSSID: {ssid}\n\nLMB: Disable"),
            Lang::Ru => format!("Точка доступа: Включена\nSSID: {ssid}\n\nЛКМ: Выключить"),
        },
        HotspotState::Inactive => match lang {
            Lang::En => "Hotspot: Disabled\n\nLMB: Enable".to_string(),
            Lang::Ru => "Точка доступа: Выключена\n\nЛКМ: Включить".to_string(),
        },
        HotspotState::Starting => match lang {
            Lang::En => "Hotspot: Starting…".to_string(),
            Lang::Ru => "Точка доступа: включается…".to_string(),
        },
        HotspotState::Stopping => match lang {
            Lang::En => "Hotspot: Stopping…".to_string(),
            Lang::Ru => "Точка доступа: выключается…".to_string(),
        },
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn get_wifi_interface_in(net_dir: &Path) -> Option<String> {
    let Ok(entries) = fs::read_dir(net_dir) else {
        return None;
    };
    let mut items: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in &items {
        if path.join("wireless").exists() {
            return Some(name.clone());
        }
    }
    for (name, _) in &items {
        if name.starts_with("wl") {
            return Some(name.clone());
        }
    }
    None
}

fn state_file_path() -> PathBuf {
    inerium_tools::sys::runtime_dir().join("inerium-hotspot.state")
}

fn is_pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn get_pending_state() -> Option<PendingKind> {
    let path = state_file_path();
    if !path.exists() {
        return None;
    }

    let age_secs = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .map(|elapsed| elapsed.as_secs());

    let content = fs::read_to_string(&path).ok()?;
    parse_pending_state(&content, age_secs, &is_pid_alive)
}

fn query_iw_info(iface: &str) -> Option<String> {
    let out = Command::new("timeout")
        .env("LC_ALL", "C")
        .args(["2", "iw", "dev", iface, "info"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn detect_hotspot_state() -> HotspotState {
    let Some(iface) = get_wifi_interface_in(Path::new("/sys/class/net")) else {
        return HotspotState::Unavailable;
    };

    if let Some(pending) = get_pending_state() {
        return match pending {
            PendingKind::Starting => HotspotState::Starting,
            PendingKind::Stopping => HotspotState::Stopping,
        };
    }

    let oper_path = PathBuf::from(format!("/sys/class/net/{iface}/operstate"));
    if let Some(oper) = read_trimmed(&oper_path)
        && oper == "down"
    {
        return HotspotState::Inactive;
    }

    if let Some(iw_text) = query_iw_info(&iface)
        && parse_iw_info_is_ap(&iw_text)
    {
        let ssid = parse_iw_info_ssid(&iw_text).unwrap_or_else(|| "Hotspot".to_string());
        return HotspotState::Active { ssid };
    }

    HotspotState::Inactive
}

#[derive(Debug, Clone, Copy)]
enum WorkerMsg {
    Refresh,
    Shutdown,
}

struct HotspotInner {
    state: HotspotState,
    buttons: Vec<glib::WeakRef<Button>>,
    worker_tx: Option<mpsc::Sender<WorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
}

/// Shared Wi-Fi hotspot indicator controller across all monitor bar windows.
pub struct HotspotController {
    inner: Rc<RefCell<HotspotInner>>,
}

impl Drop for HotspotController {
    fn drop(&mut self) {
        let (worker_tx, worker_handle) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.clear();
            (st.worker_tx.take(), st.worker_handle.take())
        };

        if let Some(tx) = worker_tx {
            let _ = tx.send(WorkerMsg::Shutdown);
        }
        if let Some(handle) = worker_handle {
            let _ = handle.join();
        }
    }
}

impl HotspotController {
    /// Creates the shared hotspot controller, starts its single worker thread, and notifies
    /// `network` on state transitions so client Wi-Fi status stays in sync.
    pub fn new(network: Weak<NetworkController>) -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<HotspotState>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-hotspot".to_string())
            .spawn(move || run_hotspot_worker(worker_rx, ui_tx))
            .ok();

        let inner = Rc::new(RefCell::new(HotspotInner {
            state: HotspotState::Unavailable,
            buttons: Vec::new(),
            worker_tx: Some(worker_tx),
            worker_handle,
        }));

        let weak_inner = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok(state) = ui_rx.recv().await {
                let Some(strong) = weak_inner.upgrade() else {
                    break;
                };
                if apply_hotspot_state(&strong, state)
                    && let Some(net) = network.upgrade()
                {
                    net.trigger_refresh();
                }
            }
        });

        Rc::new(Self { inner })
    }

    /// Attaches a hotspot indicator button to `container`.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let (state, worker_tx) = {
            let st = self.inner.borrow();
            (st.state.clone(), st.worker_tx.clone())
        };

        let btn = Button::builder()
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "hotspot-btn",
            ])
            .build();
        update_hotspot_button(&btn, &state, Lang::get());

        let mod_cfg = ctx.config.modules.get("hotspot").cloned();

        // LMB: custom action or `inerium-hotspot toggle` with immediate + post-exit refresh.
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let Some(tx) = worker_tx.clone() else {
                return;
            };
            std::thread::spawn(move || {
                let Ok(mut child) = Command::new("inerium-hotspot")
                    .arg("toggle")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    return;
                };
                std::thread::sleep(SPAWN_REFRESH_DELAY);
                let _ = tx.send(WorkerMsg::Refresh);
                let _ = child.wait();
                let _ = tx.send(WorkerMsg::Refresh);
            });
        });

        if let Some(rmb_cmd) = mod_cfg.and_then(|c| c.on_click_right) {
            let rmb = GestureClick::builder().button(3).build();
            rmb.connect_released(move |gesture, _, _, _| {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                ipc::spawn_shell_action(&rmb_cmd);
            });
            btn.add_controller(rmb);
        }

        container.append(&btn);

        let mut st = self.inner.borrow_mut();
        st.buttons.retain(|w| w.upgrade().is_some());
        st.buttons.push(btn.downgrade());
    }

    /// Triggers an immediate hotspot state refresh on the worker thread.
    pub fn trigger_refresh(&self) {
        if let Some(ref tx) = self.inner.borrow().worker_tx {
            let _ = tx.send(WorkerMsg::Refresh);
        }
    }

    /// Updates localized tooltips on all live hotspot buttons.
    pub fn refresh_locale(&self) {
        let (state, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|w| w.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|w| w.upgrade()).collect();
            (st.state.clone(), buttons)
        };
        let tooltip = format_hotspot_tooltip(&state, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(if tooltip.is_empty() {
                None
            } else {
                Some(tooltip.as_str())
            });
        }
    }
}

fn apply_hotspot_state(inner: &Rc<RefCell<HotspotInner>>, state: HotspotState) -> bool {
    let buttons: Vec<Button> = {
        let mut st = inner.borrow_mut();
        st.buttons.retain(|w| w.upgrade().is_some());
        if st.state == state {
            return false;
        }
        st.state = state.clone();
        st.buttons.iter().filter_map(|w| w.upgrade()).collect()
    };

    let lang = Lang::get();
    for btn in buttons {
        update_hotspot_button(&btn, &state, lang);
    }
    true
}

fn update_hotspot_button(btn: &Button, state: &HotspotState, lang: Lang) {
    let visible = !matches!(state, HotspotState::Unavailable);
    btn.set_visible(visible);
    btn.set_label(format_hotspot_label(state));

    let target_class = hotspot_css_class(state);
    for cls in DYNAMIC_CLASSES {
        if cls == target_class {
            btn.add_css_class(cls);
        } else {
            btn.remove_css_class(cls);
        }
    }

    let tooltip = format_hotspot_tooltip(state, lang);
    btn.set_tooltip_text(if tooltip.is_empty() {
        None
    } else {
        Some(tooltip.as_str())
    });
}

fn run_hotspot_worker(
    rx: mpsc::Receiver<WorkerMsg>,
    ui_tx: async_channel::Sender<HotspotState>,
) {
    let mut last_sent: Option<HotspotState> = None;

    loop {
        let state = detect_hotspot_state();
        let timeout = match state {
            HotspotState::Starting | HotspotState::Stopping => POLL_PENDING,
            _ => POLL_NORMAL,
        };

        if last_sent.as_ref() != Some(&state) {
            if ui_tx.send_blocking(state.clone()).is_err() {
                break;
            }
            last_sent = Some(state);
        }

        match rx.recv_timeout(timeout) {
            Ok(WorkerMsg::Refresh) => {}
            Ok(WorkerMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_iw_info_detects_ap_and_ssid() {
        let ap_output = "\
Interface wlan0
\tifindex 3
\twdev 0x1
\taddr 00:11:22:33:44:55
\tssid Inerium-AP
\ttype AP
\twiphy 0
";
        assert!(parse_iw_info_is_ap(ap_output));
        assert_eq!(parse_iw_info_ssid(ap_output), Some("Inerium-AP".to_string()));

        let sta_output = "\
Interface wlan0
\ttype managed
\tssid HomeNet
";
        assert!(!parse_iw_info_is_ap(sta_output));
        assert_eq!(parse_iw_info_ssid(sta_output), Some("HomeNet".to_string()));
        assert_eq!(parse_iw_info_ssid("Interface wlan0\n\tssid   \n"), None);
    }

    #[test]
    fn parse_pending_state_valid_dead_stale_and_empty() {
        assert_eq!(
            parse_pending_state("1234\nstarting\n", Some(5), &|pid| pid == 1234),
            Some(PendingKind::Starting)
        );
        assert_eq!(
            parse_pending_state("1234\nstopping\n", Some(10), &|pid| pid == 1234),
            Some(PendingKind::Stopping)
        );
        assert_eq!(
            parse_pending_state("1234\nstarting\n", Some(5), &|_| false),
            None
        );
        assert_eq!(
            parse_pending_state("1234\nstarting\n", Some(46), &|_| true),
            None
        );
        assert_eq!(parse_pending_state("", Some(1), &|_| false), Some(PendingKind::Starting));
        assert_eq!(parse_pending_state("", Some(3), &|_| false), None);
    }

    #[test]
    fn format_label_class_and_tooltips() {
        assert_eq!(format_hotspot_label(&HotspotState::Unavailable), "");
        assert_eq!(hotspot_css_class(&HotspotState::Unavailable), "unavailable");
        assert_eq!(format_hotspot_tooltip(&HotspotState::Unavailable, Lang::En), "");

        assert_eq!(format_hotspot_label(&HotspotState::Inactive), "󱜡");
        assert_eq!(hotspot_css_class(&HotspotState::Inactive), "inactive");
        assert_eq!(
            format_hotspot_tooltip(&HotspotState::Inactive, Lang::En),
            "Hotspot: Disabled\n\nLMB: Enable"
        );
        assert_eq!(
            format_hotspot_tooltip(&HotspotState::Inactive, Lang::Ru),
            "Точка доступа: Выключена\n\nЛКМ: Включить"
        );

        assert_eq!(format_hotspot_label(&HotspotState::Starting), "󱜠");
        assert_eq!(hotspot_css_class(&HotspotState::Starting), "starting");
        assert_eq!(
            format_hotspot_tooltip(&HotspotState::Starting, Lang::En),
            "Hotspot: Starting…"
        );
        assert_eq!(
            format_hotspot_tooltip(&HotspotState::Starting, Lang::Ru),
            "Точка доступа: включается…"
        );

        assert_eq!(format_hotspot_label(&HotspotState::Stopping), "󱜡");
        assert_eq!(hotspot_css_class(&HotspotState::Stopping), "stopping");
        assert_eq!(
            format_hotspot_tooltip(&HotspotState::Stopping, Lang::En),
            "Hotspot: Stopping…"
        );
        assert_eq!(
            format_hotspot_tooltip(&HotspotState::Stopping, Lang::Ru),
            "Точка доступа: выключается…"
        );

        let active = HotspotState::Active {
            ssid: "MyAP".to_string(),
        };
        assert_eq!(format_hotspot_label(&active), "󱜠");
        assert_eq!(hotspot_css_class(&active), "active");
        assert_eq!(
            format_hotspot_tooltip(&active, Lang::En),
            "Hotspot: Enabled\nSSID: MyAP\n\nLMB: Disable"
        );
        assert_eq!(
            format_hotspot_tooltip(&active, Lang::Ru),
            "Точка доступа: Включена\nSSID: MyAP\n\nЛКМ: Выключить"
        );
    }
}
