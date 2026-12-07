#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gdk4::BUTTON_SECONDARY;
use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation};
use inerium_i18n::tr;

use crate::hw;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtDevice {
    pub mac: String,
    pub name: String,
    pub connected: bool,
    pub paired: bool,
    pub trusted: bool,
    pub battery: Option<u8>,
    pub icon: Option<String>,
}

pub(crate) fn parse_bluetoothctl_devices(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("Device")
            && let Some(mac) = parts.next()
        {
            let rest: Vec<&str> = parts.collect();
            if !rest.is_empty() {
                let mac_str = mac.to_string();
                if seen.insert(mac_str.clone()) {
                    out.push((mac_str, rest.join(" ")));
                }
            }
        }
    }
    out
}

pub(crate) fn is_friendly_name(name: &str, mac: &str) -> bool {
    let n = name.trim();
    if n.is_empty() || n.eq_ignore_ascii_case(mac) {
        return false;
    }
    let mac_hyphens = mac.replace(':', "-");
    !n.eq_ignore_ascii_case(&mac_hyphens)
}

pub(crate) fn sort_bt_devices(devices: &mut [BtDevice]) {
    devices.sort_by(|a, b| {
        let tier = |d: &BtDevice| {
            if d.connected {
                0
            } else if d.paired {
                1
            } else if is_friendly_name(&d.name, &d.mac) {
                2
            } else {
                3
            }
        };
        tier(a)
            .cmp(&tier(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

pub(crate) fn classify_bt_icon(name: &str, icon_hint: Option<&str>) -> (&'static str, &'static str) {
    if let Some(hint) = icon_hint {
        let h = hint.to_lowercase();
        if h.contains("headset") || h.contains("headphone") || h.contains("audio") {
            return ("󰋋", "audio");
        }
        if h.contains("mouse") {
            return ("󰍽", "input");
        }
        if h.contains("keyboard") {
            return ("󰌌", "input");
        }
        if h.contains("input") || h.contains("gaming") {
            return ("󰊴", "input");
        }
        if h.contains("phone") {
            return ("󰏲", "phone");
        }
        if h.contains("computer") || h.contains("laptop") {
            return ("󰌢", "computer");
        }
    }

    let lower = name.to_lowercase();
    if ["buds", "pods", "head", "speaker", "jbl", "sony", "bose", "sound"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        ("󰋋", "audio")
    } else if lower.contains("mouse") {
        ("󰍽", "input")
    } else if lower.contains("key") {
        ("󰌌", "input")
    } else if ["phone", "iphone", "pixel", "galaxy", "android"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        ("󰏲", "phone")
    } else if ["laptop", "desktop", "macbook", "thinkpad", "computer"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        ("󰌢", "computer")
    } else {
        ("󰂯", "default")
    }
}

fn run_bt_list(args: &[&str]) -> Vec<(String, String)> {
    if let Ok(out) = Command::new("timeout")
        .args(["2", "bluetoothctl"])
        .args(args)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        && out.status.success()
    {
        return parse_bluetoothctl_devices(&String::from_utf8_lossy(&out.stdout));
    }
    Vec::new()
}

pub fn query_devices() -> Vec<BtDevice> {
    let mut devices = Vec::new();
    if !crate::hw::has_bluetooth() {
        return devices;
    }

    let connected_macs: HashSet<String> = run_bt_list(&["devices", "Connected"])
        .into_iter()
        .map(|(mac, _)| mac)
        .collect();
    let paired_macs: HashSet<String> = run_bt_list(&["devices", "Paired"])
        .into_iter()
        .map(|(mac, _)| mac)
        .collect();

    for (mac, name) in run_bt_list(&["devices"]) {
        let connected = connected_macs.contains(&mac);
        let paired = paired_macs.contains(&mac);
        let (trusted, battery, icon) = if connected || paired {
            hw::get_bluetooth_device_meta(&mac)
        } else {
            (false, None, None)
        };
        devices.push(BtDevice {
            mac,
            name,
            connected,
            paired,
            trusted,
            battery,
            icon,
        });
    }

    sort_bt_devices(&mut devices);
    devices
}

fn binary_in_path(bin: &str) -> bool {
    if let Some(paths) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&paths) {
            let full = p.join(bin);
            if full.is_file() {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = full.metadata()
                    && meta.permissions().mode() & 0o111 != 0
                {
                    return true;
                }
            }
        }
    }
    false
}

struct ScanHandle {
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
}

impl ScanHandle {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            child: Mutex::new(None),
        })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let mut guard = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

enum PowerCmd {
    TurnOff,
    TurnOn {
        scan_gen: u64,
        handle: Arc<ScanHandle>,
    },
}

fn run_scan_sequence(
    scan_gen: u64,
    handle: &Arc<ScanHandle>,
    tx: &async_channel::Sender<BtMsg>,
) {
    let start = std::time::Instant::now();
    if handle.is_cancelled() {
        return;
    }

    let cached = query_devices();
    if handle.is_cancelled() {
        return;
    }
    if !cached.is_empty() {
        let _ = tx.send_blocking(BtMsg::ScanProgress(scan_gen, cached));
    }

    let child_res = Command::new("timeout")
        .args(["10", "bluetoothctl", "--timeout", "7", "scan", "on"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    if let Ok(child) = child_res {
        let mut guard = handle.child.lock().unwrap_or_else(|e| e.into_inner());
        if handle.is_cancelled() {
            drop(guard);
            let mut c = child;
            let _ = c.kill();
            let _ = c.wait();
            return;
        }
        *guard = Some(child);
    }

    for _ in 0..3 {
        for _ in 0..20 {
            if handle.is_cancelled() {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if handle.is_cancelled() {
            return;
        }
        let interim = query_devices();
        if handle.is_cancelled() {
            return;
        }
        let _ = tx.send_blocking(BtMsg::ScanProgress(scan_gen, interim));
    }

    {
        let mut guard = handle.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut proc) = guard.take() {
            let _ = proc.wait();
        }
    }

    if handle.is_cancelled() {
        return;
    }

    let min_scan_time = Duration::from_millis(1500);
    let elapsed = start.elapsed();
    if elapsed < min_scan_time {
        thread::sleep(min_scan_time - elapsed);
    }

    if handle.is_cancelled() {
        return;
    }

    let fresh = query_devices();
    if !handle.is_cancelled() {
        let _ = tx.send_blocking(BtMsg::ScanFinished(scan_gen, fresh));
    }
}

#[derive(Debug)]
pub enum BtMsg {
    InitialDevicesLoaded(u64, bool, bool, Vec<BtDevice>),
    TogglePower(bool),
    StartScan,
    CancelScan,
    ScanProgress(u64, Vec<BtDevice>),
    ScanFinished(u64, Vec<BtDevice>),
    PollStatus,
    PollResult {
        power_gen: u64,
        has_adapter: bool,
        enabled: bool,
        devices: Vec<BtDevice>,
    },
    ToggleExpandDevice(String),
    ToggleTrusted(String, bool),
    ForgetDevice(String),
    ConnectDevice(String, bool, bool),
    DeviceActionFinished {
        mac: String,
        devices: Vec<BtDevice>,
        error: Option<String>,
    },
    OpenManager,
    Back,
}

struct BluetoothState {
    has_adapter: bool,
    enabled: bool,
    scanning: bool,
    initial_loading: bool,
    user_toggled_power: bool,
    power_gen: u64,
    scan_gen: u64,
    scan_handle: Arc<ScanHandle>,
    power_tx: Sender<PowerCmd>,
    poll_in_flight: Arc<AtomicBool>,
    syncing_switch: Rc<Cell<bool>>,
    devices: Vec<BtDevice>,
    busy_macs: HashMap<String, String>,
    last_error: Option<(String, String)>,
    status_notice: Option<String>,
    expanded_mac: Option<String>,
    needs_list_rebuild: Cell<bool>,
    scroll_to_expanded: Cell<bool>,
    nav_cb: Box<dyn Fn(&str) + 'static>,
    close_cb: Box<dyn Fn() + 'static>,
}

impl Drop for BluetoothState {
    fn drop(&mut self) {
        self.scan_handle.cancel();
    }
}

impl BluetoothState {
    fn cancel_active_scan(&mut self) -> Arc<ScanHandle> {
        self.scan_gen = self.scan_gen.wrapping_add(1);
        self.scan_handle.cancel();
        let next = ScanHandle::new();
        self.scan_handle = next.clone();
        next
    }
}

struct ViewWidgets {
    pwr_switch: gtk4::Switch,
    mgr_btn: Button,
    scan_btn: Button,
    notice_lbl: Label,
    scroll_win: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
}

fn sync_header_ui(widgets: &ViewWidgets, state: &BluetoothState) {
    if widgets.pwr_switch.is_active() != state.enabled {
        state.syncing_switch.set(true);
        widgets.pwr_switch.set_active(state.enabled);
        state.syncing_switch.set(false);
    }
    widgets.pwr_switch.set_sensitive(state.has_adapter);
    widgets
        .mgr_btn
        .set_sensitive(state.has_adapter && state.enabled);
    widgets
        .scan_btn
        .set_sensitive(state.has_adapter && state.enabled && !state.scanning);
    widgets.scan_btn.set_label(if state.scanning {
        tr("󰑐  Scanning...", "󰑐  Поиск...")
    } else {
        tr("󰑐  Scan", "󰑐  Поиск")
    });
    widgets.notice_lbl.set_visible(state.status_notice.is_some());
    widgets
        .notice_lbl
        .set_label(state.status_notice.as_deref().unwrap_or(""));
}

fn flush_list_rebuild(
    widgets: &ViewWidgets,
    state: &BluetoothState,
    tx: &async_channel::Sender<BtMsg>,
) {
    if !state.needs_list_rebuild.get() {
        return;
    }
    state.needs_list_rebuild.set(false);
    let should_scroll = state.scroll_to_expanded.replace(false);

    let vadj = widgets.scroll_win.vadjustment();
    let prev_val = vadj.value();

    let exp_widget = populate_list(
        &widgets.list_box,
        &state.devices,
        state.expanded_mac.as_deref(),
        state.has_adapter,
        state.enabled,
        state.scanning,
        state.initial_loading,
        &state.busy_macs,
        state.last_error.as_ref(),
        tx,
    );

    let vadj_weak = vadj.downgrade();
    let scroll_weak = widgets.scroll_win.downgrade();
    let exp_weak = exp_widget.map(|c| c.downgrade());
    glib::idle_add_local_once(move || {
        let (Some(vadj), Some(scroll_win)) = (vadj_weak.upgrade(), scroll_weak.upgrade()) else {
            return;
        };
        let max_val = (vadj.upper() - vadj.page_size()).max(0.0);
        if should_scroll
            && let Some(exp) = exp_weak.as_ref().and_then(|w| w.upgrade())
            && let Some(rect) = exp.compute_bounds(&scroll_win)
        {
            let bottom = rect.y() + rect.height();
            let viewport_h = vadj.page_size();
            if (bottom as f64) > viewport_h {
                let diff = (bottom as f64) - viewport_h + 12.0;
                let new_val = (prev_val + diff).min(max_val);
                vadj.set_value(new_val);
                return;
            }
        }
        vadj.set_value(prev_val.min(max_val));
    });
}

#[allow(clippy::too_many_arguments)]
fn populate_list(
    list_box: &gtk4::Box,
    devices: &[BtDevice],
    expanded_mac: Option<&str>,
    has_adapter: bool,
    enabled: bool,
    scanning: bool,
    initial_loading: bool,
    busy_macs: &HashMap<String, String>,
    last_error: Option<&(String, String)>,
    tx: &async_channel::Sender<BtMsg>,
) -> Option<gtk4::Box> {
    while let Some(child) = list_box.first_child() {
        list_box.remove(&child);
    }

    if !has_adapter {
        let empty_lbl = Label::new(Some(tr(
            "Bluetooth adapter not found",
            "Bluetooth-адаптер не найден",
        )));
        empty_lbl.add_css_class("cc-meta");
        empty_lbl.set_margin_top(20);
        list_box.append(&empty_lbl);
        return None;
    }

    if devices.is_empty() {
        let empty_lbl = Label::new(Some(if scanning || initial_loading {
            tr(
                "󰑐 Searching for Bluetooth devices...",
                "󰑐 Поиск Bluetooth-устройств...",
            )
        } else if enabled {
            tr(
                "No devices found. Click «Scan»",
                "Устройства не найдены. Нажмите «Поиск»",
            )
        } else {
            tr("Bluetooth is disabled", "Bluetooth выключен")
        }));
        empty_lbl.add_css_class("cc-meta");
        empty_lbl.set_margin_top(20);
        list_box.append(&empty_lbl);
        return None;
    }

    let mut expanded_card = None;

    for dev in devices {
        let busy_status = busy_macs.get(&dev.mac);
        let is_busy = busy_status.is_some();

        let card = gtk4::Box::new(Orientation::Vertical, 0);
        card.add_css_class("card-item");
        if dev.connected {
            card.add_css_class("active");
        } else if is_busy {
            card.add_css_class("connecting");
        }
        let is_exp = expanded_mac == Some(dev.mac.as_str());
        if is_exp {
            card.add_css_class("expanded");
            expanded_card = Some(card.clone());
        }

        // Header row
        let header_row = gtk4::Box::new(Orientation::Horizontal, 8);

        // Clickable main area (icon + text + badge)
        let main_box = gtk4::Box::new(Orientation::Horizontal, 8);
        main_box.set_hexpand(true);
        main_box.set_sensitive(!is_busy);
        if !is_busy {
            main_box.set_cursor_from_name(Some("pointer"));
        }

        let (ico_str, ico_class) = classify_bt_icon(&dev.name, dev.icon.as_deref());
        let ico = Label::new(Some(ico_str));
        ico.add_css_class("card-icon");
        if dev.connected {
            ico.add_css_class("connected");
        } else if ico_class != "default" {
            ico.add_css_class(ico_class);
        }
        main_box.append(&ico);

        let txt = gtk4::Box::new(Orientation::Vertical, 1);
        txt.set_hexpand(true);
        let name_lbl = Label::new(Some(&dev.name));
        name_lbl.add_css_class("card-title");
        name_lbl.set_xalign(0.0);
        name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        txt.append(&name_lbl);

        let sub_str = if dev.connected {
            if let Some(pct) = dev.battery {
                format!("{} • 󰥈 {}%", tr("Connected", "Подключено"), pct)
            } else {
                tr("Connected", "Подключено").to_string()
            }
        } else {
            dev.mac.clone()
        };
        let sub_lbl = Label::new(Some(&sub_str));
        sub_lbl.add_css_class("card-sub");
        sub_lbl.set_xalign(0.0);
        txt.append(&sub_lbl);
        main_box.append(&txt);

        let badge = Label::new(None);
        badge.add_css_class("card-badge");
        if let Some(status_txt) = busy_status {
            badge.set_label(status_txt);
            badge.add_css_class("connecting");
            badge.set_visible(true);
        } else if dev.connected {
            badge.set_label(tr("󰄬  Connected", "󰄬  Подключено"));
            badge.add_css_class("connected");
            badge.set_visible(true);
        } else if dev.paired {
            badge.set_label(tr("Paired", "Сохранено"));
            badge.add_css_class("paired");
            badge.set_visible(true);
        } else {
            badge.set_visible(false);
        }
        main_box.append(&badge);

        header_row.append(&main_box);

        // Chevron expand button on the right inside the card
        let chevron_btn = Button::new();
        chevron_btn.add_css_class("card-chevron");
        let chev_lbl = Label::new(Some(if is_exp { "󰅃" } else { "󰅀" }));
        chevron_btn.set_child(Some(&chev_lbl));
        chevron_btn.set_cursor_from_name(Some("pointer"));
        chevron_btn.set_tooltip_text(Some(tr("Quick Actions", "Быстрые действия")));

        let tx_chev = tx.clone();
        let mac_chev = dev.mac.clone();
        chevron_btn.connect_clicked(move |_| {
            let _ = tx_chev.try_send(BtMsg::ToggleExpandDevice(mac_chev.clone()));
        });
        header_row.append(&chevron_btn);

        card.append(&header_row);

        // Inline error hint if last operation for this device failed
        if let Some((err_mac, err_msg)) = last_error
            && err_mac == &dev.mac
        {
            let err_lbl = Label::new(Some(&format!("󰀦 {}", err_msg)));
            err_lbl.add_css_class("card-sub");
            err_lbl.set_xalign(0.0);
            err_lbl.set_wrap(true);
            err_lbl.set_margin_top(4);
            card.append(&err_lbl);
        }

        // Tooltip on the entire card
        let mut tip = format!(
            "{}: {}\nMAC: {}\n{}: {}",
            tr("Device", "Устройство"),
            dev.name,
            dev.mac,
            tr("Status", "Статус"),
            if dev.connected {
                tr("Connected", "Подключено")
            } else if dev.paired {
                tr("Paired", "Сопряжено")
            } else {
                tr("Available", "Доступно")
            }
        );
        if let Some(pct) = dev.battery {
            tip.push_str(&format!("\n{}: {}%", tr("Battery", "Батарея"), pct));
        }
        if dev.paired || dev.connected {
            tip.push_str(&format!(
                "\n{}: {}",
                tr("Auto-connect", "Автоподключение"),
                if dev.trusted {
                    tr("On", "Вкл")
                } else {
                    tr("Off", "Выкл")
                }
            ));
        }
        card.set_tooltip_text(Some(&tip));

        // Primary click on main_box -> connect / disconnect / pair
        if !is_busy {
            let mac = dev.mac.clone();
            let is_conn = dev.connected;
            let is_paired = dev.paired;
            let tx_main = tx.clone();
            let main_gesture = gtk4::GestureClick::new();
            main_gesture.set_button(gdk4::BUTTON_PRIMARY);
            main_gesture.connect_released(move |_, _, _, _| {
                let _ = tx_main.try_send(BtMsg::ConnectDevice(mac.clone(), is_conn, is_paired));
            });
            main_box.add_controller(main_gesture);
        }

        // Right-click gesture on the entire card -> toggle expand
        let tx_right = tx.clone();
        let mac_right = dev.mac.clone();
        let right_gesture = gtk4::GestureClick::new();
        right_gesture.set_button(BUTTON_SECONDARY);
        right_gesture.connect_pressed(move |_, _, _, _| {
            let _ = tx_right.try_send(BtMsg::ToggleExpandDevice(mac_right.clone()));
        });
        card.add_controller(right_gesture);

        // Integrated Accordion Drawer INSIDE the card
        if is_exp {
            let sep = gtk4::Separator::new(Orientation::Horizontal);
            sep.add_css_class("card-drawer-sep");
            card.append(&sep);

            let drawer = gtk4::Box::new(Orientation::Horizontal, 6);
            drawer.add_css_class("card-drawer-inner");
            drawer.set_hexpand(true);
            drawer.set_homogeneous(true);

            if dev.paired || dev.connected {
                // 1. Autoconnect (Trusted) toggle chip
                let trust_btn = Button::new();
                trust_btn.add_css_class("drawer-chip");
                trust_btn.set_hexpand(true);
                trust_btn.set_sensitive(!is_busy);
                if dev.trusted {
                    trust_btn.add_css_class("on");
                    trust_btn.set_label(tr("󰑐  Auto: On", "󰑐  Авто: Вкл"));
                } else {
                    trust_btn.set_label(tr("󰑐  Auto: Off", "󰑐  Авто: Выкл"));
                }
                trust_btn.set_tooltip_text(Some(tr(
                    "Allow automatic connection from this device",
                    "Автоматически подключаться к этому устройству при обнаружении",
                )));
                let tx_trust = tx.clone();
                let mac_trust = dev.mac.clone();
                let cur_trust = dev.trusted;
                trust_btn.connect_clicked(move |_| {
                    let _ = tx_trust.try_send(BtMsg::ToggleTrusted(mac_trust.clone(), !cur_trust));
                });
                drawer.append(&trust_btn);

                // 2. Forget device chip
                let forget_btn = Button::with_label(tr("󰆴  Forget", "󰆴  Забыть"));
                forget_btn.add_css_class("drawer-chip");
                forget_btn.add_css_class("danger");
                forget_btn.set_hexpand(true);
                forget_btn.set_sensitive(!is_busy);
                forget_btn.set_tooltip_text(Some(tr(
                    "Remove and unpair this Bluetooth device",
                    "Удалить сопряжение с устройством",
                )));
                let tx_forget = tx.clone();
                let mac_forget = dev.mac.clone();
                forget_btn.connect_clicked(move |_| {
                    let _ = tx_forget.try_send(BtMsg::ForgetDevice(mac_forget.clone()));
                });
                drawer.append(&forget_btn);

                // 3. Connect / Disconnect chip
                if dev.connected {
                    let disc_btn = Button::with_label(tr("󰑐  Disconnect", "󰑐  Отключить"));
                    disc_btn.add_css_class("drawer-chip");
                    disc_btn.set_hexpand(true);
                    disc_btn.set_sensitive(!is_busy);
                    let tx_d = tx.clone();
                    let m_d = dev.mac.clone();
                    disc_btn.connect_clicked(move |_| {
                        let _ = tx_d.try_send(BtMsg::ConnectDevice(m_d.clone(), true, true));
                    });
                    drawer.append(&disc_btn);
                } else {
                    let conn_btn = Button::with_label(tr("󰄬  Connect", "󰄬  Подключить"));
                    conn_btn.add_css_class("drawer-chip");
                    conn_btn.set_hexpand(true);
                    conn_btn.set_sensitive(!is_busy);
                    let tx_c = tx.clone();
                    let m_c = dev.mac.clone();
                    conn_btn.connect_clicked(move |_| {
                        let _ = tx_c.try_send(BtMsg::ConnectDevice(m_c.clone(), false, true));
                    });
                    drawer.append(&conn_btn);
                }
            } else {
                // New/unpaired device
                let pair_btn = Button::with_label(tr("󰄬  Pair", "󰄬  Сопряжение"));
                pair_btn.add_css_class("drawer-chip");
                pair_btn.set_hexpand(true);
                pair_btn.set_sensitive(!is_busy);
                let tx_p = tx.clone();
                let m_p = dev.mac.clone();
                pair_btn.connect_clicked(move |_| {
                    let _ = tx_p.try_send(BtMsg::ConnectDevice(m_p.clone(), false, false));
                });
                drawer.append(&pair_btn);

                let info_chip = Label::new(Some(&format!("󰋼 MAC: {}", dev.mac)));
                info_chip.add_css_class("drawer-chip");
                info_chip.add_css_class("info");
                info_chip.set_hexpand(true);
                drawer.append(&info_chip);
            }

            card.append(&drawer);
        }

        list_box.append(&card);
    }

    expanded_card
}

fn build_widgets(
    tx: &async_channel::Sender<BtMsg>,
    syncing_switch: &Rc<Cell<bool>>,
    has_adapter: bool,
    enabled: bool,
) -> (gtk4::Box, ViewWidgets) {
    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.add_css_class("popup-container");
    root.set_size_request(380, 400);

    // Header
    let header = gtk4::Box::new(Orientation::Horizontal, 8);
    header.set_valign(Align::Center);

    let back_btn = Button::with_label(tr("‹ Back", "‹ Назад"));
    back_btn.add_css_class("back-btn");
    back_btn.set_valign(Align::Center);
    {
        let tx = tx.clone();
        back_btn.connect_clicked(move |_| {
            let _ = tx.try_send(BtMsg::Back);
        });
    }

    let title_lbl = Label::new(Some("Bluetooth"));
    title_lbl.add_css_class("cc-host");
    title_lbl.set_hexpand(true);
    title_lbl.set_xalign(0.0);
    title_lbl.set_valign(Align::Center);

    let pwr_switch = gtk4::Switch::new();
    pwr_switch.set_active(enabled);
    pwr_switch.set_sensitive(has_adapter);
    pwr_switch.set_valign(Align::Center);
    {
        let tx = tx.clone();
        let syncing = Rc::clone(syncing_switch);
        pwr_switch.connect_state_set(move |_, state| {
            if syncing.get() {
                return glib::Propagation::Proceed;
            }
            let _ = tx.try_send(BtMsg::TogglePower(state));
            glib::Propagation::Proceed
        });
    }

    header.append(&back_btn);
    header.append(&title_lbl);
    header.append(&pwr_switch);
    root.append(&header);

    // Subheader with Scan and Manager
    let subheader = gtk4::Box::new(Orientation::Horizontal, 8);

    let devices_lbl = Label::new(Some(tr("DEVICES", "УСТРОЙСТВА")));
    devices_lbl.add_css_class("cc-label");
    devices_lbl.set_xalign(0.0);
    devices_lbl.set_hexpand(true);

    let mgr_btn = Button::with_label(tr("󰒓  Manager", "󰒓  Менеджер"));
    mgr_btn.add_css_class("cc-chip");
    mgr_btn.set_sensitive(has_adapter && enabled);
    mgr_btn.set_tooltip_text(Some(tr(
        "Open Bluetooth Manager",
        "Открыть менеджер Bluetooth",
    )));
    {
        let tx = tx.clone();
        mgr_btn.connect_clicked(move |_| {
            let _ = tx.try_send(BtMsg::OpenManager);
        });
    }

    let scan_btn = Button::with_label(tr("󰑐  Scan", "󰑐  Поиск"));
    scan_btn.add_css_class("cc-chip");
    scan_btn.set_sensitive(has_adapter && enabled);
    {
        let tx = tx.clone();
        scan_btn.connect_clicked(move |_| {
            let _ = tx.try_send(BtMsg::StartScan);
        });
    }

    subheader.append(&devices_lbl);
    subheader.append(&mgr_btn);
    subheader.append(&scan_btn);
    root.append(&subheader);

    // Inline status notice (e.g. missing manager)
    let notice_lbl = Label::new(None);
    notice_lbl.add_css_class("cc-meta");
    notice_lbl.set_visible(false);
    notice_lbl.set_xalign(0.0);
    notice_lbl.set_wrap(true);
    root.append(&notice_lbl);

    // Devices List
    let scroll_win = gtk4::ScrolledWindow::new();
    scroll_win.add_css_class("list-scroll");
    scroll_win.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::External);
    scroll_win.set_overlay_scrolling(false);
    scroll_win.set_propagate_natural_height(false);
    scroll_win.set_min_content_height(280);
    scroll_win.set_max_content_height(280);
    scroll_win.set_vexpand(true);

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    scroll_win.set_child(Some(&list_box));
    root.append(&scroll_win);

    let widgets = ViewWidgets {
        pwr_switch,
        mgr_btn,
        scan_btn,
        notice_lbl,
        scroll_win,
        list_box,
    };

    (root, widgets)
}

pub fn build_bluetooth_view<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let has_adapter = hw::has_bluetooth();
    let enabled = has_adapter && hw::is_bluetooth_rfkill_unblocked();
    let syncing_switch = Rc::new(Cell::new(false));
    let scan_handle = ScanHandle::new();

    let (tx, rx) = async_channel::unbounded::<BtMsg>();
    let (root, widgets) = build_widgets(&tx, &syncing_switch, has_adapter, enabled);

    let (power_tx, power_rx) = channel::<PowerCmd>();
    {
        let pwr_tx = tx.clone();
        thread::spawn(move || {
            while let Ok(cmd) = power_rx.recv() {
                match cmd {
                    PowerCmd::TurnOff => {
                        hw::set_bluetooth_enabled_sync(false);
                    }
                    PowerCmd::TurnOn { scan_gen, handle } => {
                        if handle.is_cancelled() {
                            continue;
                        }
                        hw::set_bluetooth_enabled_sync(true);
                        if handle.is_cancelled() {
                            continue;
                        }
                        let ready = hw::wait_for_bluetooth_ready(Duration::from_secs(3));
                        if handle.is_cancelled() {
                            continue;
                        }
                        if ready {
                            run_scan_sequence(scan_gen, &handle, &pwr_tx);
                        } else {
                            let _ = pwr_tx.send_blocking(BtMsg::ScanFinished(scan_gen, Vec::new()));
                        }
                    }
                }
            }
        });
    }

    let mut state = BluetoothState {
        has_adapter,
        enabled,
        scanning: false,
        initial_loading: enabled,
        user_toggled_power: false,
        power_gen: 0,
        scan_gen: 0,
        scan_handle,
        power_tx,
        poll_in_flight: Arc::new(AtomicBool::new(false)),
        syncing_switch,
        devices: Vec::new(),
        busy_macs: HashMap::new(),
        last_error: None,
        status_notice: None,
        expanded_mac: None,
        needs_list_rebuild: Cell::new(false),
        scroll_to_expanded: Cell::new(false),
        nav_cb: Box::new(nav_cb),
        close_cb: Box::new(close_cb),
    };

    let _ = populate_list(
        &widgets.list_box,
        &state.devices,
        None,
        has_adapter,
        enabled,
        false,
        enabled,
        &state.busy_macs,
        None,
        &tx,
    );

    if enabled {
        let tx_init = tx.clone();
        let init_gen = state.power_gen;
        thread::spawn(move || {
            let real_has = hw::has_bluetooth();
            let real_enabled = real_has && hw::is_bluetooth_enabled();
            let fresh = if real_enabled {
                query_devices()
            } else {
                Vec::new()
            };
            let _ = tx_init.send_blocking(BtMsg::InitialDevicesLoaded(
                init_gen,
                real_has,
                real_enabled,
                fresh,
            ));
        });
    }

    // Message loop on GTK main thread
    {
        let tx = tx.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                match msg {
                    BtMsg::PollStatus => {
                        if !state.scanning && !state.initial_loading {
                            if state
                                .poll_in_flight
                                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                                .is_err()
                            {
                                continue;
                            }
                            let guard_flag = Arc::clone(&state.poll_in_flight);
                            let tx_poll = tx.clone();
                            let p_gen = state.power_gen;
                            thread::spawn(move || {
                                let has_adapter = hw::has_bluetooth();
                                let real_enabled = has_adapter && hw::is_bluetooth_enabled();
                                let fresh = if real_enabled {
                                    query_devices()
                                } else {
                                    Vec::new()
                                };
                                guard_flag.store(false, Ordering::Release);
                                let _ = tx_poll.send_blocking(BtMsg::PollResult {
                                    power_gen: p_gen,
                                    has_adapter,
                                    enabled: real_enabled,
                                    devices: fresh,
                                });
                            });
                        }
                    }
                    BtMsg::InitialDevicesLoaded(op_gen, has_adapter, real_enabled, fresh) => {
                        if state.user_toggled_power || op_gen != state.power_gen {
                            continue;
                        }
                        state.initial_loading = false;
                        state.has_adapter = has_adapter;
                        state.enabled = real_enabled;
                        if state.enabled {
                            state.devices = fresh;
                        } else {
                            state.devices.clear();
                        }
                        state.needs_list_rebuild.set(true);
                    }
                    BtMsg::PollResult {
                        power_gen,
                        has_adapter,
                        enabled,
                        devices,
                    } => {
                        if power_gen != state.power_gen || state.scanning {
                            continue;
                        }
                        let mut changed = false;
                        if state.has_adapter != has_adapter {
                            state.has_adapter = has_adapter;
                            changed = true;
                        }
                        if state.enabled != enabled {
                            state.enabled = enabled;
                            changed = true;
                        }
                        if !state.enabled {
                            if !state.devices.is_empty() {
                                state.devices.clear();
                                changed = true;
                            }
                        } else if devices != state.devices {
                            state.devices = devices;
                            changed = true;
                        }
                        if changed {
                            state.needs_list_rebuild.set(true);
                        }
                    }
                    BtMsg::TogglePower(pwr) => {
                        state.user_toggled_power = true;
                        state.power_gen = state.power_gen.wrapping_add(1);
                        state.enabled = pwr;
                        state.initial_loading = false;
                        state.status_notice = None;
                        state.last_error = None;
                        let handle = state.cancel_active_scan();
                        state.needs_list_rebuild.set(true);

                        if !pwr {
                            state.scanning = false;
                            state.devices.clear();
                            state.busy_macs.clear();
                            let _ = state.power_tx.send(PowerCmd::TurnOff);
                        } else {
                            state.scanning = true;
                            state.devices.clear();
                            let _ = state.power_tx.send(PowerCmd::TurnOn {
                                scan_gen: state.scan_gen,
                                handle,
                            });
                        }
                    }
                    BtMsg::StartScan => {
                        if !state.has_adapter || !state.enabled {
                            continue;
                        }
                        state.status_notice = None;
                        let handle = state.cancel_active_scan();
                        let scan_gen = state.scan_gen;
                        state.scanning = true;
                        state.needs_list_rebuild.set(true);
                        let tx_scan = tx.clone();
                        thread::spawn(move || {
                            let _ = hw::wait_for_bluetooth_ready(Duration::from_secs(2));
                            run_scan_sequence(scan_gen, &handle, &tx_scan);
                        });
                    }
                    BtMsg::CancelScan => {
                        if state.scanning {
                            state.cancel_active_scan();
                            state.scanning = false;
                            state.needs_list_rebuild.set(true);
                        }
                    }
                    BtMsg::ScanProgress(op_gen, devices) => {
                        if op_gen != state.scan_gen || !state.enabled {
                            continue;
                        }
                        state.devices = devices;
                        state.needs_list_rebuild.set(true);
                    }
                    BtMsg::ScanFinished(op_gen, fresh) => {
                        if op_gen != state.scan_gen {
                            continue;
                        }
                        state.scanning = false;
                        if !state.enabled {
                            state.devices.clear();
                            state.needs_list_rebuild.set(true);
                        } else {
                            state.devices = fresh;
                            state.needs_list_rebuild.set(true);
                        }
                    }
                    BtMsg::ConnectDevice(mac, is_conn, is_paired) => {
                        if state.busy_macs.contains_key(&mac) {
                            continue;
                        }
                        let status_lbl = if is_conn {
                            tr("󰑐 Disconnecting...", "󰑐 Отключение...")
                        } else if !is_paired {
                            tr("󰑐 Pairing...", "󰑐 Сопряжение...")
                        } else {
                            tr("󰑐 Connecting...", "󰑐 Подключение...")
                        };
                        state.busy_macs.insert(mac.clone(), status_lbl.to_string());
                        if state.last_error.as_ref().is_some_and(|(m, _)| m == &mac) {
                            state.last_error = None;
                        }
                        state.needs_list_rebuild.set(true);

                        let tx_conn = tx.clone();
                        thread::spawn(move || {
                            let mut error: Option<String> = None;
                            if is_conn {
                                let ok = Command::new("timeout")
                                    .args(["5", "bluetoothctl", "disconnect", &mac])
                                    .env("LC_ALL", "C.UTF-8")
                                    .stdin(Stdio::null())
                                    .status()
                                    .is_ok_and(|st| st.success());
                                if !ok {
                                    error = Some(
                                        tr(
                                            "Failed to disconnect device",
                                            "Не удалось отключить устройство",
                                        )
                                        .to_string(),
                                    );
                                }
                            } else if !is_paired {
                                let pair_ok = Command::new("timeout")
                                    .args(["12", "bluetoothctl", "pair", &mac])
                                    .env("LC_ALL", "C.UTF-8")
                                    .stdin(Stdio::null())
                                    .status()
                                    .is_ok_and(|st| st.success());
                                if !pair_ok {
                                    error = Some(
                                        tr(
                                            "Pairing failed (PIN may be required in Manager)",
                                            "Ошибка сопряжения (возможно, нужен PIN в Менеджере)",
                                        )
                                        .to_string(),
                                    );
                                } else {
                                    let _ = Command::new("timeout")
                                        .args(["3", "bluetoothctl", "trust", &mac])
                                        .env("LC_ALL", "C.UTF-8")
                                        .stdin(Stdio::null())
                                        .status();
                                    let conn_ok = Command::new("timeout")
                                        .args(["8", "bluetoothctl", "connect", &mac])
                                        .env("LC_ALL", "C.UTF-8")
                                        .stdin(Stdio::null())
                                        .status()
                                        .is_ok_and(|st| st.success());
                                    if !conn_ok {
                                        error = Some(
                                            tr(
                                                "Paired, but connection failed",
                                                "Сопряжено, но не удалось подключиться",
                                            )
                                            .to_string(),
                                        );
                                    }
                                }
                            } else {
                                let conn_ok = Command::new("timeout")
                                    .args(["8", "bluetoothctl", "connect", &mac])
                                    .env("LC_ALL", "C.UTF-8")
                                    .stdin(Stdio::null())
                                    .status()
                                    .is_ok_and(|st| st.success());
                                if !conn_ok {
                                    error = Some(
                                        tr("Connection failed", "Не удалось подключиться")
                                            .to_string(),
                                    );
                                }
                            }
                            let fresh = query_devices();
                            let _ = tx_conn.send_blocking(BtMsg::DeviceActionFinished {
                                mac,
                                devices: fresh,
                                error,
                            });
                        });
                    }
                    BtMsg::DeviceActionFinished {
                        mac,
                        devices,
                        error,
                    } => {
                        state.busy_macs.remove(&mac);
                        state.last_error = error.map(|e| (mac, e));
                        if !state.enabled {
                            state.devices.clear();
                        } else {
                            state.devices = devices;
                        }
                        state.needs_list_rebuild.set(true);
                    }
                    BtMsg::ToggleExpandDevice(mac) => {
                        if state.expanded_mac.as_ref() == Some(&mac) {
                            state.expanded_mac = None;
                        } else {
                            state.expanded_mac = Some(mac);
                            state.scroll_to_expanded.set(true);
                        }
                        state.needs_list_rebuild.set(true);
                    }
                    BtMsg::ToggleTrusted(mac, trust) => {
                        if state.busy_macs.contains_key(&mac) {
                            continue;
                        }
                        state.busy_macs.insert(
                            mac.clone(),
                            tr("󰑐 Updating...", "󰑐 Обновление...").to_string(),
                        );
                        state.needs_list_rebuild.set(true);
                        let tx_trust = tx.clone();
                        thread::spawn(move || {
                            let ok = hw::set_bluetooth_trusted(&mac, trust);
                            let fresh = query_devices();
                            let _ = tx_trust.send_blocking(BtMsg::DeviceActionFinished {
                                mac,
                                devices: fresh,
                                error: if ok {
                                    None
                                } else {
                                    Some(
                                        tr(
                                            "Failed to update auto-connect",
                                            "Не удалось обновить автоподключение",
                                        )
                                        .to_string(),
                                    )
                                },
                            });
                        });
                    }
                    BtMsg::ForgetDevice(mac) => {
                        if state.busy_macs.contains_key(&mac) {
                            continue;
                        }
                        state.expanded_mac = None;
                        state.busy_macs.insert(
                            mac.clone(),
                            tr("󰑐 Forgetting...", "󰑐 Удаление...").to_string(),
                        );
                        state.needs_list_rebuild.set(true);
                        let tx_forget = tx.clone();
                        thread::spawn(move || {
                            let ok = hw::remove_bluetooth_device(&mac);
                            let fresh = query_devices();
                            let _ = tx_forget.send_blocking(BtMsg::DeviceActionFinished {
                                mac,
                                devices: fresh,
                                error: if ok {
                                    None
                                } else {
                                    Some(
                                        tr(
                                            "Failed to remove device",
                                            "Не удалось удалить устройство",
                                        )
                                        .to_string(),
                                    )
                                },
                            });
                        });
                    }
                    BtMsg::OpenManager => {
                        let mut launched = false;
                        for bin in ["blueman-manager", "overskride", "blueberry"] {
                            if binary_in_path(bin) {
                                let mut uwsm = Command::new("uwsm");
                                uwsm.args(["app", "--", bin]);
                                if crate::hw::spawn_reaped(uwsm).is_err() {
                                    let _ = crate::hw::spawn_reaped(Command::new(bin));
                                }
                                launched = true;
                                break;
                            }
                        }
                        if launched {
                            state.status_notice = None;
                            (state.close_cb)();
                        } else {
                            state.status_notice = Some(
                                tr(
                                    "No Bluetooth manager found (blueman-manager / overskride)",
                                    "Менеджер Bluetooth не найден (blueman-manager / overskride)",
                                )
                                .to_string(),
                            );
                        }
                    }
                    BtMsg::Back => {
                        state.cancel_active_scan();
                        state.scanning = false;
                        (state.nav_cb)("control");
                    }
                }

                sync_header_ui(&widgets, &state);
                flush_list_rebuild(&widgets, &state, &tx);
            }
        });
    }

    // Cancel active scan when popup is unmapped
    {
        let tx_unmap = tx.clone();
        root.connect_unmap(move |_| {
            let _ = tx_unmap.try_send(BtMsg::CancelScan);
        });
    }

    // Periodic polling while popup is mapped
    let root_weak = root.downgrade();
    let tx_timer = tx.clone();
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    let timer_id_cb = Rc::clone(&timer_id);
    let source_id = glib::timeout_add_local(Duration::from_millis(1500), move || {
        let Some(r) = root_weak.upgrade() else {
            timer_id_cb.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        if r.is_mapped()
            && let Err(async_channel::TrySendError::Closed(_)) =
                tx_timer.try_send(BtMsg::PollStatus)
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

    (root, 380, 400, Box::new(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bluetoothctl_devices() {
        let raw = "\
No default controller available
Device AA:BB:CC:DD:EE:01 Sony WH-1000XM5
Device AA:BB:CC:DD:EE:01 Sony WH-1000XM5
Device 11:22:33:44:55:66 11-22-33-44-55-66
invalid line
";
        let parsed = parse_bluetoothctl_devices(raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            (
                "AA:BB:CC:DD:EE:01".to_string(),
                "Sony WH-1000XM5".to_string()
            )
        );
        assert_eq!(
            parsed[1],
            (
                "11:22:33:44:55:66".to_string(),
                "11-22-33-44-55-66".to_string()
            )
        );
    }

    #[test]
    fn test_is_friendly_name() {
        assert!(is_friendly_name("AirPods Pro", "AA:BB:CC:DD:EE:FF"));
        assert!(!is_friendly_name("AA:BB:CC:DD:EE:FF", "AA:BB:CC:DD:EE:FF"));
        assert!(!is_friendly_name("aa-bb-cc-dd-ee-ff", "AA:BB:CC:DD:EE:FF"));
        assert!(!is_friendly_name("   ", "AA:BB:CC:DD:EE:FF"));
    }

    #[test]
    fn test_sort_bt_devices() {
        let mk = |mac: &str, name: &str, connected: bool, paired: bool| BtDevice {
            mac: mac.to_string(),
            name: name.to_string(),
            connected,
            paired,
            trusted: false,
            battery: None,
            icon: None,
        };
        let mut list = vec![
            mk("00:00:00:00:00:01", "00-00-00-00-00-01", false, false),
            mk("00:00:00:00:00:02", "Zebra Speaker", false, false),
            mk("00:00:00:00:00:03", "Paired Mouse", false, true),
            mk("00:00:00:00:00:04", "Connected Buds", true, true),
        ];
        sort_bt_devices(&mut list);
        assert_eq!(list[0].name, "Connected Buds");
        assert_eq!(list[1].name, "Paired Mouse");
        assert_eq!(list[2].name, "Zebra Speaker");
        assert_eq!(list[3].name, "00-00-00-00-00-01");
    }
}
