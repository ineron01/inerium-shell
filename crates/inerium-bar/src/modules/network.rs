use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, GestureClick};
use inerium_hw::network::{parse_iw_info_is_ap, query_iw_info, run_nmcli, sorted_net_entries};
use inerium_i18n::Lang;
use inerium_tools::bar::{BuiltinModuleConfig, render_module_template};
use inerium_tools::sys::posix::get_interface_ipv4;

use crate::ipc;
use crate::modules::widget_popup_anchor;
use crate::monitors::BarWindowContext;

const POLL_NORMAL: Duration = Duration::from_millis(3000);
const POLL_SEARCHING: Duration = Duration::from_millis(500);
const AP_CACHE_TTL: Duration = Duration::from_secs(30);
const DYNAMIC_CLASSES: [&str; 4] = ["ethernet", "wifi", "connecting", "disconnected"];

/// Current network connectivity state for the bar indicator.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NetState {
    Ethernet { iface: String, ip: Option<String> },
    WifiConnected { iface: String, ip: Option<String> },
    WifiSearching { iface: String },
    WifiDisabled { iface: String },
    #[default]
    Disconnected,
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn is_iface_ap_mode(iface: &str) -> bool {
    query_iw_info(iface).is_some_and(|text| parse_iw_info_is_ap(&text))
}

fn is_wifi_radio_enabled() -> bool {
    if let Some(unblocked) = inerium_hw::rfkill::is_rfkill_unblocked("wlan") {
        return unblocked;
    }

    for (name, path) in sorted_net_entries(Path::new("/sys/class/net")) {
        if (name.starts_with("wl") || path.join("wireless").exists())
            && let Some(flags_str) = read_trimmed(&path.join("flags"))
            && let Ok(flags) = u32::from_str_radix(flags_str.trim_start_matches("0x"), 16)
        {
            return (flags & 0x1) != 0;
        }
    }

    false
}

/// Detects the active network state from `net_dir` using injected IP, AP, and radio probes.
pub fn detect_network_in(
    net_dir: &Path,
    get_ip: &dyn Fn(&str) -> Option<String>,
    is_ap: &dyn Fn(&str) -> bool,
    radio_enabled: &dyn Fn() -> bool,
) -> NetState {
    let entries = sorted_net_entries(net_dir);
    let mut eth_up_no_ip: Option<String> = None;

    // 1. Check Ethernet first; return immediately on active IP without calling is_ap().
    for (name, path) in &entries {
        if name.starts_with("en") || name.starts_with("eth") {
            let carrier = read_trimmed(&path.join("carrier")).unwrap_or_default();
            let oper = read_trimmed(&path.join("operstate")).unwrap_or_default();
            if carrier == "1" && oper == "up" {
                if let Some(ip) = get_ip(name) {
                    return NetState::Ethernet {
                        iface: name.clone(),
                        ip: Some(ip),
                    };
                }
                if eth_up_no_ip.is_none() {
                    eth_up_no_ip = Some(name.clone());
                }
            }
        }
    }

    // 2. Check Wi-Fi interfaces (excluding active AP/hotspot interfaces).
    let mut wifi_connected: Option<(String, String)> = None;
    let mut wifi_searching: Option<String> = None;
    let mut wifi_client_iface: Option<String> = None;

    for (name, path) in &entries {
        if name.starts_with("wl") || path.join("wireless").exists() {
            let oper = read_trimmed(&path.join("operstate")).unwrap_or_default();
            let carrier = read_trimmed(&path.join("carrier")).unwrap_or_default();
            let link_up = oper == "up" || (oper == "unknown" && carrier == "1");
            if link_up {
                if is_ap(name) {
                    continue;
                }
                if let Some(ip) = get_ip(name) {
                    if wifi_connected.is_none() {
                        wifi_connected = Some((name.clone(), ip));
                    }
                } else if wifi_searching.is_none() {
                    wifi_searching = Some(name.clone());
                }
            }
            if wifi_client_iface.is_none() {
                wifi_client_iface = Some(name.clone());
            }
        }
    }

    if let Some((iface, ip)) = wifi_connected {
        return NetState::WifiConnected {
            iface,
            ip: Some(ip),
        };
    }

    if let Some(iface) = eth_up_no_ip {
        return NetState::Ethernet { iface, ip: None };
    }

    if let Some(iface) = wifi_searching {
        return NetState::WifiSearching { iface };
    }

    if let Some(iface) = wifi_client_iface {
        if radio_enabled() {
            return NetState::WifiSearching { iface };
        }
        return NetState::WifiDisabled { iface };
    }

    NetState::Disconnected
}

/// Returns the Nerd Font icon + short label for `state` in horizontal or vertical mode.
pub fn format_network_label_oriented(state: &NetState, vertical: bool) -> &'static str {
    if vertical {
        return match state {
            NetState::Ethernet { .. } => "󰈀",
            NetState::WifiConnected { .. } => "󰤨",
            NetState::WifiSearching { .. } => "󰤩",
            NetState::WifiDisabled { .. } | NetState::Disconnected => "󰤭",
        };
    }
    match state {
        NetState::Ethernet { .. } => "󰈀 Eth",
        NetState::WifiConnected { .. } => "󰤨 WiFi",
        NetState::WifiSearching { .. } => "󰤩 WiFi",
        NetState::WifiDisabled { .. } | NetState::Disconnected => "󰤭",
    }
}

/// Returns the Nerd Font icon + short label for `state`.
#[allow(dead_code)]
pub fn format_network_label(state: &NetState) -> &'static str {
    format_network_label_oriented(state, false)
}

/// Returns the CSS state class name for `state`.
pub fn network_css_class(state: &NetState) -> &'static str {
    match state {
        NetState::Ethernet { .. } => "ethernet",
        NetState::WifiConnected { .. } => "wifi",
        NetState::WifiSearching { .. } => "connecting",
        NetState::WifiDisabled { .. } | NetState::Disconnected => "disconnected",
    }
}

/// Formats a plain localized tooltip for `state` without Pango markup or hex colors.
pub fn format_network_tooltip(state: &NetState, lang: Lang) -> String {
    match state {
        NetState::Ethernet { iface, ip } => match lang {
            Lang::En => {
                let ip_str = ip.as_deref().unwrap_or("Acquiring...");
                format!(
                    "󰈀 Ethernet\nInterface: {iface}\nIP Address: {ip_str}\nStatus: Connected\nLMB: Networks & Wi-Fi · RMB: Toggle · MMB: Connection Settings"
                )
            }
            Lang::Ru => {
                let ip_str = ip.as_deref().unwrap_or("Получение...");
                format!(
                    "󰈀 Проводная сеть\nИнтерфейс: {iface}\nIP-адрес: {ip_str}\nСтатус: Подключено\nЛКМ: Сети и Wi-Fi · ПКМ: Вкл/выкл · СКМ: Настройка соединений"
                )
            }
        },
        NetState::WifiConnected { iface, ip } => match lang {
            Lang::En => {
                let ip_str = ip.as_deref().unwrap_or("Acquiring...");
                format!(
                    "󰤨 Wireless Network\nInterface: {iface}\nIP Address: {ip_str}\nStatus: Online\nLMB: Networks & Wi-Fi · RMB: Toggle · MMB: Connection Settings"
                )
            }
            Lang::Ru => {
                let ip_str = ip.as_deref().unwrap_or("Получение...");
                format!(
                    "󰤨 Беспроводная сеть\nИнтерфейс: {iface}\nIP-адрес: {ip_str}\nСтатус: В сети\nЛКМ: Сети и Wi-Fi · ПКМ: Вкл/выкл · СКМ: Настройка соединений"
                )
            }
        },
        NetState::WifiSearching { iface } => match lang {
            Lang::En => format!(
                "󰤩 Wireless Network\nInterface: {iface}\nStatus: Searching / Connecting...\nLMB: Networks & Wi-Fi · RMB: Toggle · MMB: Connection Settings"
            ),
            Lang::Ru => format!(
                "󰤩 Беспроводная сеть\nИнтерфейс: {iface}\nСтатус: Поиск сетей / Подключение...\nЛКМ: Сети и Wi-Fi · ПКМ: Вкл/выкл · СКМ: Настройка соединений"
            ),
        },
        NetState::WifiDisabled { iface } => match lang {
            Lang::En => format!(
                "󰤭 Wi-Fi Disabled\nInterface: {iface}\nStatus: Radio off\nLMB: Networks & Wi-Fi · RMB: Turn On · MMB: Connection Settings"
            ),
            Lang::Ru => format!(
                "󰤭 Wi-Fi выключен\nИнтерфейс: {iface}\nСтатус: Модуль выключен\nЛКМ: Сети и Wi-Fi · ПКМ: Включить · СКМ: Настройка соединений"
            ),
        },
        NetState::Disconnected => match lang {
            Lang::En => {
                "󰤭 Network Disconnected\nInterfaces inactive\nLMB: Networks & Wi-Fi · MMB: Connection Settings".to_string()
            }
            Lang::Ru => {
                "󰤭 Сеть отключена\nИнтерфейсы не активны\nЛКМ: Сети и Wi-Fi · СКМ: Настройка соединений".to_string()
            }
        },
    }
}

#[derive(Debug, Clone, Copy)]
enum WorkerMsg {
    Refresh,
    Toggle,
    Shutdown,
}

#[derive(PartialEq, Eq)]
struct ApCacheKey {
    iface: String,
    operstate: String,
    has_ip: bool,
}

/// Formats the network bar label respecting `[modules.network]` `format` and `format_icons`.
pub fn format_network_with_config(
    state: &NetState,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) -> String {
    let default_text = format_network_label_oriented(state, vertical);
    let Some(cfg) = cfg else {
        return default_text.to_string();
    };
    if cfg.format.is_none() && cfg.format_icons.is_none() {
        return default_text.to_string();
    }

    let (key, iface, short) = match state {
        NetState::Ethernet { iface, .. } => ("ethernet", iface.as_str(), "Eth"),
        NetState::WifiConnected { iface, .. } => ("wifi", iface.as_str(), "WiFi"),
        NetState::WifiSearching { iface } => ("connecting", iface.as_str(), "WiFi"),
        NetState::WifiDisabled { iface } => ("disconnected", iface.as_str(), ""),
        NetState::Disconnected => ("disconnected", "", ""),
    };
    let default_icon = match state {
        NetState::Ethernet { .. } => "󰈀",
        NetState::WifiConnected { .. } => "󰤨",
        NetState::WifiSearching { .. } => "󰤩",
        NetState::WifiDisabled { .. } | NetState::Disconnected => "󰤭",
    };
    let icon = cfg
        .format_icons
        .as_ref()
        .and_then(|fi| fi.pick_by_key(key))
        .unwrap_or(default_icon);

    if let Some(tpl) = cfg
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return render_module_template(
            tpl,
            &[
                ("icon", icon),
                ("name", iface),
                ("text", if short.is_empty() { default_text } else { short }),
            ],
        );
    }

    if vertical || short.is_empty() {
        icon.to_string()
    } else {
        format!("{icon} {short}")
    }
}

struct NetworkInner {
    state: NetState,
    mod_cfg: Option<BuiltinModuleConfig>,
    buttons: Vec<(glib::WeakRef<Button>, bool)>,
    worker_tx: Option<mpsc::Sender<WorkerMsg>>,
    worker_handle: Option<JoinHandle<()>>,
}

/// Shared network indicator controller across all monitor bar windows.
pub struct NetworkController {
    inner: Rc<RefCell<NetworkInner>>,
}

impl Drop for NetworkController {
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

impl NetworkController {
    /// Creates the shared network controller and starts its single background polling thread.
    pub fn new() -> Rc<Self> {
        let (worker_tx, worker_rx) = mpsc::channel::<WorkerMsg>();
        let (ui_tx, ui_rx) = async_channel::unbounded::<NetState>();

        let worker_handle = std::thread::Builder::new()
            .name("inerium-bar-network".to_string())
            .spawn(move || run_network_worker(worker_rx, ui_tx))
            .ok();

        let inner = Rc::new(RefCell::new(NetworkInner {
            state: NetState::Disconnected,
            mod_cfg: None,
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
                apply_network_state(&strong, state);
            }
        });

        Rc::new(Self { inner })
    }

    /// Updates `[modules.network]` configuration across live widgets.
    pub fn sync_config(&self, cfg: Option<BuiltinModuleConfig>) {
        let (state, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.mod_cfg = cfg.clone();
            st.buttons.retain(|(w, _)| w.upgrade().is_some());
            let buttons: Vec<(Button, bool)> = st
                .buttons
                .iter()
                .filter_map(|(w, v)| Some((w.upgrade()?, *v)))
                .collect();
            (st.state.clone(), buttons)
        };
        let lang = Lang::get();
        for (btn, vertical) in buttons {
            update_network_button(&btn, &state, lang, vertical, cfg.as_ref());
        }
    }

    /// Attaches a network indicator button to `container`.
    pub fn attach(&self, ctx: &BarWindowContext, container: &GtkBox, in_group: bool) {
        let mod_cfg = ctx.config.modules.get("network").cloned();
        self.inner.borrow_mut().mod_cfg = mod_cfg.clone();

        let vertical = ctx.resolved.position.is_vertical();
        let state = self.inner.borrow().state.clone();

        let btn = Button::builder()
            .focusable(false)
            .css_classes([
                if in_group { "bar-item" } else { "bar-island" },
                "network-btn",
            ])
            .build();
        update_network_button(&btn, &state, Lang::get(), vertical, mod_cfg.as_ref());

        // LMB: custom action or network popup.
        let lmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click.clone());
        let win_weak = ctx.window.downgrade();
        let btn_weak = btn.downgrade();
        let connector = ctx.connector.clone();
        let resolved = ctx.resolved.clone();
        btn.connect_clicked(move |_| {
            if let Some(ref cmd) = lmb_cmd {
                ipc::spawn_shell_action(cmd);
                return;
            }
            let anchor = win_weak
                .upgrade()
                .zip(btn_weak.upgrade())
                .and_then(|(w, b)| widget_popup_anchor(&w, &b, &resolved));
            ipc::send_popup_command_anchored_async(
                "network",
                anchor,
                Some(&connector),
                resolved.position,
            );
        });

        // RMB: custom action or native toggle.
        let rmb_cmd = mod_cfg.as_ref().and_then(|c| c.on_click_right.clone());
        let tx_for_rmb = self.inner.borrow().worker_tx.clone();
        let rmb = GestureClick::builder().button(3).build();
        rmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(ref cmd) = rmb_cmd {
                ipc::spawn_shell_action(cmd);
            } else if let Some(ref tx) = tx_for_rmb {
                let _ = tx.send(WorkerMsg::Toggle);
            }
        });
        btn.add_controller(rmb);

        // MMB: custom action or nm-connection-editor.
        let mmb_cmd = mod_cfg
            .and_then(|c| c.on_click_middle)
            .unwrap_or_else(|| "uwsm app -- nm-connection-editor".to_string());
        let mmb = GestureClick::builder().button(2).build();
        mmb.connect_released(move |gesture, _, _, _| {
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            ipc::spawn_shell_action(&mmb_cmd);
        });
        btn.add_controller(mmb);

        container.append(&btn);

        let mut st = self.inner.borrow_mut();
        st.buttons.retain(|(w, _)| w.upgrade().is_some());
        st.buttons.push((btn.downgrade(), vertical));
    }

    /// Triggers an immediate network state refresh on the worker thread.
    pub fn trigger_refresh(&self) {
        if let Some(ref tx) = self.inner.borrow().worker_tx {
            let _ = tx.send(WorkerMsg::Refresh);
        }
    }

    /// Updates localized tooltips on all live network buttons.
    pub fn refresh_locale(&self) {
        let (state, buttons) = {
            let mut st = self.inner.borrow_mut();
            st.buttons.retain(|(w, _)| w.upgrade().is_some());
            let buttons: Vec<Button> = st.buttons.iter().filter_map(|(w, _)| w.upgrade()).collect();
            (st.state.clone(), buttons)
        };
        let tooltip = format_network_tooltip(&state, Lang::get());
        for btn in buttons {
            btn.set_tooltip_text(Some(&tooltip));
        }
    }
}

fn apply_network_state(inner: &Rc<RefCell<NetworkInner>>, state: NetState) {
    let (mod_cfg, buttons) = {
        let mut st = inner.borrow_mut();
        st.buttons.retain(|(w, _)| w.upgrade().is_some());
        if st.state == state {
            return;
        }
        st.state = state.clone();
        let buttons: Vec<(Button, bool)> = st
            .buttons
            .iter()
            .filter_map(|(w, v)| Some((w.upgrade()?, *v)))
            .collect();
        (st.mod_cfg.clone(), buttons)
    };

    let lang = Lang::get();
    for (btn, vertical) in buttons {
        update_network_button(&btn, &state, lang, vertical, mod_cfg.as_ref());
    }
}

fn update_network_button(
    btn: &Button,
    state: &NetState,
    lang: Lang,
    vertical: bool,
    cfg: Option<&BuiltinModuleConfig>,
) {
    btn.set_label(&format_network_with_config(state, vertical, cfg));
    let target_class = network_css_class(state);
    for cls in DYNAMIC_CLASSES {
        if cls == target_class {
            btn.add_css_class(cls);
        } else {
            btn.remove_css_class(cls);
        }
    }
    btn.set_tooltip_text(Some(&format_network_tooltip(state, lang)));
}

fn run_network_worker(rx: mpsc::Receiver<WorkerMsg>, ui_tx: async_channel::Sender<NetState>) {
    let mut ap_cache: Option<(ApCacheKey, bool, Instant)> = None;
    let mut last_sent: Option<NetState> = None;

    loop {
        let ap_cache_cell = RefCell::new(ap_cache.take());
        let state = detect_network_in(
            Path::new("/sys/class/net"),
            &get_interface_ipv4,
            &|iface| {
                let operstate =
                    read_trimmed(&PathBuf::from(format!("/sys/class/net/{iface}/operstate")))
                        .unwrap_or_default();
                let has_ip = get_interface_ipv4(iface).is_some();
                let key = ApCacheKey {
                    iface: iface.to_string(),
                    operstate,
                    has_ip,
                };
                let now = Instant::now();
                if let Some((ref cached_key, cached_val, ts)) = *ap_cache_cell.borrow()
                    && *cached_key == key
                    && now.duration_since(ts) < AP_CACHE_TTL
                {
                    return cached_val;
                }
                let val = is_iface_ap_mode(iface);
                *ap_cache_cell.borrow_mut() = Some((key, val, now));
                val
            },
            &is_wifi_radio_enabled,
        );
        ap_cache = ap_cache_cell.into_inner();

        let timeout = match state {
            NetState::WifiSearching { .. } => POLL_SEARCHING,
            _ => POLL_NORMAL,
        };

        if last_sent.as_ref() != Some(&state) {
            if ui_tx.send_blocking(state.clone()).is_err() {
                break;
            }
            last_sent = Some(state);
        }

        match rx.recv_timeout(timeout) {
            Ok(WorkerMsg::Refresh) => {
                ap_cache = None;
            }
            Ok(WorkerMsg::Toggle) => {
                toggle_network_native();
                ap_cache = None;
            }
            Ok(WorkerMsg::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn notify_desktop(app: &str, icon: &str, summary: &str, body: &str) {
    if let Ok(mut child) = Command::new("timeout")
        .args(["2", "notify-send", "-a", app, "-i", icon, summary, body])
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

fn toggle_network_native() {
    let lang = Lang::get();
    let app = match lang {
        Lang::En => "Network",
        Lang::Ru => "Сеть",
    };

    let eth_if = sorted_net_entries(Path::new("/sys/class/net"))
        .into_iter()
        .find(|(name, path)| {
            (name.starts_with("en") || name.starts_with("eth"))
                && read_trimmed(&path.join("carrier")).as_deref() == Some("1")
        })
        .map(|(name, _)| name);

    if let Some(iface) = eth_if {
        let is_connected = run_nmcli(3, &["-t", "-f", "DEVICE,STATE", "dev"])
            .ok()
            .filter(|o| o.status.success())
            .is_some_and(|o| {
                let prefix = format!("{iface}:");
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|l| l.strip_prefix(&prefix).is_some_and(|s| s.trim() == "connected"))
            });

        let summary = match lang {
            Lang::En => "Ethernet Network",
            Lang::Ru => "Сеть Ethernet",
        };
        if is_connected {
            let _ = run_nmcli(5, &["dev", "disconnect", &iface]);
            let body = match lang {
                Lang::En => format!("Cable connected, interface {iface} disconnected"),
                Lang::Ru => format!("Кабель подключен, интерфейс {iface} отключен"),
            };
            notify_desktop(app, "network-offline", summary, &body);
        } else {
            let _ = run_nmcli(5, &["dev", "connect", &iface]);
            let body = match lang {
                Lang::En => format!("Interface {iface} connected"),
                Lang::Ru => format!("Интерфейс {iface} подключен"),
            };
            notify_desktop(app, "network-transmit-receive", summary, &body);
        }
        return;
    }

    let wifi_enabled = run_nmcli(3, &["radio", "wifi"])
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "enabled");

    let summary = match lang {
        Lang::En => "Wireless Network",
        Lang::Ru => "Беспроводная сеть",
    };
    if wifi_enabled {
        let _ = run_nmcli(5, &["radio", "wifi", "off"]);
        let body = match lang {
            Lang::En => "Wi-Fi radio disabled",
            Lang::Ru => "Wi-Fi модуль выключен",
        };
        notify_desktop(app, "network-wireless-offline", summary, body);
    } else {
        let _ = run_nmcli(5, &["radio", "wifi", "on"]);
        let body = match lang {
            Lang::En => "Wi-Fi radio enabled, scanning...",
            Lang::Ru => "Wi-Fi модуль включен, поиск сетей...",
        };
        notify_desktop(app, "network-wireless-signal-excellent", summary, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_net_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "inerium-bar-net-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp net dir");
        dir
    }

    fn write_iface(root: &Path, name: &str, carrier: &str, operstate: &str, wireless: bool) {
        let iface_dir = root.join(name);
        fs::create_dir_all(&iface_dir).expect("create iface dir");
        fs::write(iface_dir.join("carrier"), format!("{carrier}\n")).expect("write carrier");
        fs::write(iface_dir.join("operstate"), format!("{operstate}\n")).expect("write operstate");
        if wireless {
            fs::create_dir_all(iface_dir.join("wireless")).expect("create wireless dir");
        }
    }

    #[test]
    fn detect_network_in_ethernet_with_ip_skips_ap_probe() {
        let dir = make_temp_net_dir("eth-ip");
        write_iface(&dir, "eth0", "1", "up", false);
        write_iface(&dir, "wlan0", "1", "up", true);

        let ap_calls = Cell::new(0u32);
        let state = detect_network_in(
            &dir,
            &|iface| (iface == "eth0").then(|| "192.168.1.10".to_string()),
            &|_| {
                ap_calls.set(ap_calls.get() + 1);
                false
            },
            &|| true,
        );

        assert_eq!(
            state,
            NetState::Ethernet {
                iface: "eth0".to_string(),
                ip: Some("192.168.1.10".to_string()),
            }
        );
        assert_eq!(ap_calls.get(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_network_in_skips_ap_and_uses_sorted_order() {
        let dir = make_temp_net_dir("ap-skip");
        write_iface(&dir, "wl0_ap", "1", "up", true);
        write_iface(&dir, "wl1_sta", "1", "up", true);

        let state = detect_network_in(
            &dir,
            &|iface| match iface {
                "wl0_ap" => Some("10.42.0.1".to_string()),
                "wl1_sta" => Some("192.168.0.42".to_string()),
                _ => None,
            },
            &|iface| iface == "wl0_ap",
            &|| true,
        );

        assert_eq!(
            state,
            NetState::WifiConnected {
                iface: "wl1_sta".to_string(),
                ip: Some("192.168.0.42".to_string()),
            }
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_network_in_disabled_searching_and_disconnected() {
        let dir = make_temp_net_dir("states");
        write_iface(&dir, "wlan0", "0", "down", true);

        let searching = detect_network_in(&dir, &|_| None, &|_| false, &|| true);
        assert_eq!(
            searching,
            NetState::WifiSearching {
                iface: "wlan0".to_string(),
            }
        );

        let disabled = detect_network_in(&dir, &|_| None, &|_| false, &|| false);
        assert_eq!(
            disabled,
            NetState::WifiDisabled {
                iface: "wlan0".to_string(),
            }
        );
        let _ = fs::remove_dir_all(&dir);

        let empty_dir = make_temp_net_dir("empty");
        let disconnected = detect_network_in(&empty_dir, &|_| None, &|_| false, &|| false);
        assert_eq!(disconnected, NetState::Disconnected);
        let _ = fs::remove_dir_all(&empty_dir);
    }

    #[test]
    fn format_label_class_and_tooltips() {
        let eth = NetState::Ethernet {
            iface: "enp1s0".to_string(),
            ip: Some("10.0.0.2".to_string()),
        };
        assert_eq!(format_network_label(&eth), "󰈀 Eth");
        assert_eq!(network_css_class(&eth), "ethernet");
        assert!(format_network_tooltip(&eth, Lang::En).contains("10.0.0.2"));
        assert!(format_network_tooltip(&eth, Lang::Ru).contains("Подключено"));

        let eth_no_ip = NetState::Ethernet {
            iface: "enp1s0".to_string(),
            ip: None,
        };
        assert!(format_network_tooltip(&eth_no_ip, Lang::En).contains("Acquiring..."));
        assert!(format_network_tooltip(&eth_no_ip, Lang::Ru).contains("Получение..."));

        let wifi = NetState::WifiConnected {
            iface: "wlan0".to_string(),
            ip: Some("192.168.1.5".to_string()),
        };
        assert_eq!(format_network_label(&wifi), "󰤨 WiFi");
        assert_eq!(network_css_class(&wifi), "wifi");
        assert!(format_network_tooltip(&wifi, Lang::En).contains("Online"));
        assert!(format_network_tooltip(&wifi, Lang::Ru).contains("В сети"));

        let searching = NetState::WifiSearching {
            iface: "wlan0".to_string(),
        };
        assert_eq!(format_network_label(&searching), "󰤩 WiFi");
        assert_eq!(network_css_class(&searching), "connecting");

        let disabled = NetState::WifiDisabled {
            iface: "wlan0".to_string(),
        };
        assert_eq!(format_network_label(&disabled), "󰤭");
        assert_eq!(network_css_class(&disabled), "disconnected");
        assert!(format_network_tooltip(&disabled, Lang::En).contains("RMB: Turn On"));
        assert!(format_network_tooltip(&disabled, Lang::Ru).contains("ПКМ: Включить"));

        assert_eq!(format_network_label(&NetState::Disconnected), "󰤭");
        assert_eq!(network_css_class(&NetState::Disconnected), "disconnected");
        assert!(!format_network_tooltip(&NetState::Disconnected, Lang::En).contains("RMB:"));
        assert!(!format_network_tooltip(&NetState::Disconnected, Lang::Ru).contains("ПКМ:"));
    }

    #[test]
    fn format_network_label_oriented_vertical_uses_glyph_only() {
        let eth = NetState::Ethernet {
            iface: "eth0".to_string(),
            ip: None,
        };
        let wifi = NetState::WifiConnected {
            iface: "wlan0".to_string(),
            ip: None,
        };
        let searching = NetState::WifiSearching {
            iface: "wlan0".to_string(),
        };
        assert_eq!(format_network_label_oriented(&eth, true), "󰈀");
        assert_eq!(format_network_label_oriented(&wifi, true), "󰤨");
        assert_eq!(format_network_label_oriented(&searching, true), "󰤩");
        assert_eq!(format_network_label_oriented(&NetState::Disconnected, true), "󰤭");
    }
}
