use std::collections::{HashMap, HashSet};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gdk4::BUTTON_SECONDARY;
use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Orientation};
use inerium_i18n::tr;
use relm4::prelude::*;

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
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[0] == "Device" {
            let mac = parts[1].to_string();
            if seen.insert(mac.clone()) {
                out.push((mac, parts[2..].join(" ")));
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
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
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

fn run_scan_sequence(scan_gen: u64, handle: &Arc<ScanHandle>, sender: &ComponentSender<BluetoothModel>) {
    let start = std::time::Instant::now();
    if handle.is_cancelled() {
        return;
    }

    let cached = query_devices();
    if handle.is_cancelled() {
        return;
    }
    if !cached.is_empty() {
        let _ = sender.input_sender().send(BtMsg::ScanProgress(scan_gen, cached));
    }

    let child_res = Command::new("timeout")
        .args(["10", "bluetoothctl", "--timeout", "7", "scan", "on"])
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    if let Ok(child) = child_res
        && let Ok(mut guard) = handle.child.lock()
    {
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
        let _ = sender.input_sender().send(BtMsg::ScanProgress(scan_gen, interim));
    }

    if let Ok(mut guard) = handle.child.lock()
        && let Some(mut proc) = guard.take()
    {
        let _ = proc.wait();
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
        let _ = sender.input_sender().send(BtMsg::ScanFinished(scan_gen, fresh));
    }
}

pub struct BluetoothModel {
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
    syncing_switch: std::rc::Rc<std::cell::Cell<bool>>,
    devices: Vec<BtDevice>,
    busy_macs: HashMap<String, String>,
    last_error: Option<(String, String)>,
    status_notice: Option<String>,
    expanded_mac: Option<String>,
    needs_list_rebuild: std::cell::Cell<bool>,
    scroll_to_expanded: std::cell::Cell<bool>,
    nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

impl Drop for BluetoothModel {
    fn drop(&mut self) {
        self.scan_handle.cancel();
    }
}

impl BluetoothModel {
    fn cancel_active_scan(&mut self) -> Arc<ScanHandle> {
        self.scan_gen = self.scan_gen.wrapping_add(1);
        self.scan_handle.cancel();
        let next = ScanHandle::new();
        self.scan_handle = next.clone();
        next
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

pub struct BluetoothInit {
    pub nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    pub close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

#[relm4::component(pub)]
impl SimpleComponent for BluetoothModel {
    type Input = BtMsg;
    type Output = ();
    type Init = BluetoothInit;

    view! {
        #[root]
        gtk4::Box {
            add_css_class: "popup-container",
            set_orientation: Orientation::Vertical,
            set_spacing: 10,
            set_size_request: (380, 400),

            // Header
            gtk4::Box {
                set_orientation: Orientation::Horizontal,
                set_spacing: 8,
                set_valign: Align::Center,

                gtk4::Button {
                    add_css_class: "back-btn",
                    set_label: &tr("‹ Back", "‹ Назад"),
                    set_valign: Align::Center,
                    connect_clicked => BtMsg::Back,
                },

                gtk4::Label {
                    add_css_class: "cc-host",
                    set_label: "Bluetooth",
                    set_hexpand: true,
                    set_xalign: 0.0,
                    set_valign: Align::Center,
                },

                #[name = "pwr_switch"]
                gtk4::Switch {
                    set_active: model.enabled,
                    #[watch]
                    set_sensitive: model.has_adapter,
                    set_valign: Align::Center,
                    connect_state_set[sender, syncing_switch] => move |_, state| {
                        if syncing_switch.get() {
                            return glib::Propagation::Proceed;
                        }
                        sender.input(BtMsg::TogglePower(state));
                        glib::Propagation::Proceed
                    },
                },
            },

            // Subheader with Scan and Manager
            gtk4::Box {
                set_orientation: Orientation::Horizontal,
                set_spacing: 8,

                gtk4::Label {
                    add_css_class: "cc-label",
                    set_label: &tr("DEVICES", "УСТРОЙСТВА"),
                    set_xalign: 0.0,
                    set_hexpand: true,
                },

                #[name = "mgr_btn"]
                gtk4::Button {
                    add_css_class: "cc-chip",
                    #[watch]
                    set_sensitive: model.has_adapter && model.enabled,
                    set_tooltip_text: Some(tr("Open Bluetooth Manager", "Открыть менеджер Bluetooth")),
                    set_label: tr("󰒓  Manager", "󰒓  Менеджер"),
                    connect_clicked => BtMsg::OpenManager,
                },

                #[name = "scan_btn"]
                gtk4::Button {
                    add_css_class: "cc-chip",
                    #[watch]
                    set_sensitive: model.has_adapter && model.enabled && !model.scanning,
                    #[watch]
                    set_label: if model.scanning {
                        tr("󰑐  Scanning...", "󰑐  Поиск...")
                    } else {
                        tr("󰑐  Scan", "󰑐  Поиск")
                    },
                    connect_clicked => BtMsg::StartScan,
                },
            },

            // Inline status notice (e.g. missing manager)
            gtk4::Label {
                add_css_class: "cc-meta",
                #[watch]
                set_visible: model.status_notice.is_some(),
                #[watch]
                set_label: model.status_notice.as_deref().unwrap_or(""),
                set_xalign: 0.0,
                set_wrap: true,
            },

            // Devices List
            #[name = "scroll_win"]
            gtk4::ScrolledWindow {
                add_css_class: "list-scroll",
                set_policy: (gtk4::PolicyType::Never, gtk4::PolicyType::External),
                set_overlay_scrolling: false,
                set_propagate_natural_height: false,
                set_min_content_height: 280,
                set_max_content_height: 280,
                set_vexpand: true,

                #[name = "list_box"]
                gtk4::Box {
                    set_orientation: Orientation::Vertical,
                    set_spacing: 4,
                },

            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let has_adapter = hw::has_bluetooth();
        let enabled = has_adapter && hw::is_bluetooth_rfkill_unblocked();
        let devices = Vec::new();
        let syncing_switch = std::rc::Rc::new(std::cell::Cell::new(false));
        let scan_handle = ScanHandle::new();

        let (power_tx, power_rx) = channel::<PowerCmd>();
        let pwr_sender = sender.clone();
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
                            run_scan_sequence(scan_gen, &handle, &pwr_sender);
                        } else {
                            let _ = pwr_sender
                                .input_sender()
                                .send(BtMsg::ScanFinished(scan_gen, Vec::new()));
                        }
                    }
                }
            }
        });

        let model = BluetoothModel {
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
            syncing_switch: syncing_switch.clone(),
            devices: devices.clone(),
            busy_macs: HashMap::new(),
            last_error: None,
            status_notice: None,
            expanded_mac: None,
            needs_list_rebuild: std::cell::Cell::new(false),
            scroll_to_expanded: std::cell::Cell::new(false),
            nav_cb: init.nav_cb,
            close_cb: init.close_cb,
        };

        let widgets = view_output!();

        let _ = populate_list(
            &widgets.list_box,
            &devices,
            None,
            has_adapter,
            enabled,
            false,
            enabled,
            &model.busy_macs,
            None,
            &sender,
        );

        if enabled {
            let s_init = sender.clone();
            let init_gen = model.power_gen;
            std::thread::spawn(move || {
                let real_has = hw::has_bluetooth();
                let real_enabled = real_has && hw::is_bluetooth_enabled();
                let fresh = if real_enabled {
                    query_devices()
                } else {
                    Vec::new()
                };
                let _ = s_init
                    .input_sender()
                    .send(BtMsg::InitialDevicesLoaded(init_gen, real_has, real_enabled, fresh));
            });
        }

        let s_unmap = sender.clone();
        root.connect_unmap(move |_| {
            let _ = s_unmap.input_sender().send(BtMsg::CancelScan);
        });

        let root_weak = root.downgrade();
        let s_poll = sender.clone();
        glib::timeout_add_local(Duration::from_millis(1500), move || {
            let Some(r) = root_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if r.is_mapped()
                && s_poll.input_sender().send(BtMsg::PollStatus).is_err()
            {
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });

        ComponentParts { model, widgets }
    }

    fn post_view() {
        if pwr_switch.is_active() != self.enabled {
            self.syncing_switch.set(true);
            pwr_switch.set_active(self.enabled);
            self.syncing_switch.set(false);
        }
        if !self.needs_list_rebuild.get() {
            return;
        }
        self.needs_list_rebuild.set(false);
        let should_scroll = self.scroll_to_expanded.replace(false);

        let vadj = scroll_win.vadjustment();
        let prev_val = vadj.value();

        let exp_widget = populate_list(
            list_box,
            &self.devices,
            self.expanded_mac.as_deref(),
            self.has_adapter,
            self.enabled,
            self.scanning,
            self.initial_loading,
            &self.busy_macs,
            self.last_error.as_ref(),
            &sender,
        );

        let vadj_clone = vadj.clone();
        let scroll_win_clone = scroll_win.clone();
        glib::idle_add_local(move || {
            let max_val = (vadj_clone.upper() - vadj_clone.page_size()).max(0.0);
            if should_scroll
                && let Some(rect) = exp_widget.as_ref().and_then(|c| c.compute_bounds(&scroll_win_clone))
            {
                let bottom = rect.y() + rect.height();
                let viewport_h = vadj_clone.page_size();
                if (bottom as f64) > viewport_h {
                    let diff = (bottom as f64) - viewport_h + 12.0;
                    let new_val = (prev_val + diff).min(max_val);
                    vadj_clone.set_value(new_val);
                    return glib::ControlFlow::Break;
                }
            }
            vadj_clone.set_value(prev_val.min(max_val));
            glib::ControlFlow::Break
        });
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            BtMsg::PollStatus => {
                if !self.scanning && !self.initial_loading {
                    if self
                        .poll_in_flight
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        return;
                    }
                    let guard_flag = self.poll_in_flight.clone();
                    let s_poll = sender.clone();
                    let p_gen = self.power_gen;
                    std::thread::spawn(move || {
                        let has_adapter = hw::has_bluetooth();
                        let real_enabled = has_adapter && hw::is_bluetooth_enabled();
                        let fresh = if real_enabled {
                            query_devices()
                        } else {
                            Vec::new()
                        };
                        guard_flag.store(false, Ordering::Release);
                        let _ = s_poll.input_sender().send(BtMsg::PollResult {
                            power_gen: p_gen,
                            has_adapter,
                            enabled: real_enabled,
                            devices: fresh,
                        });
                    });
                }
            }
            BtMsg::InitialDevicesLoaded(op_gen, has_adapter, real_enabled, fresh) => {
                if self.user_toggled_power || op_gen != self.power_gen {
                    return;
                }
                self.initial_loading = false;
                self.has_adapter = has_adapter;
                self.enabled = real_enabled;
                if self.enabled {
                    self.devices = fresh;
                } else {
                    self.devices.clear();
                }
                self.needs_list_rebuild.set(true);
            }
            BtMsg::PollResult {
                power_gen,
                has_adapter,
                enabled,
                devices,
            } => {
                if power_gen != self.power_gen || self.scanning {
                    return;
                }
                let mut changed = false;
                if self.has_adapter != has_adapter {
                    self.has_adapter = has_adapter;
                    changed = true;
                }
                if self.enabled != enabled {
                    self.enabled = enabled;
                    changed = true;
                }
                if !self.enabled {
                    if !self.devices.is_empty() {
                        self.devices.clear();
                        changed = true;
                    }
                } else if devices != self.devices {
                    self.devices = devices;
                    changed = true;
                }
                if changed {
                    self.needs_list_rebuild.set(true);
                }
            }
            BtMsg::TogglePower(state) => {
                self.user_toggled_power = true;
                self.power_gen = self.power_gen.wrapping_add(1);
                self.enabled = state;
                self.initial_loading = false;
                self.status_notice = None;
                self.last_error = None;
                let handle = self.cancel_active_scan();
                self.needs_list_rebuild.set(true);

                if !state {
                    self.scanning = false;
                    self.devices.clear();
                    self.busy_macs.clear();
                    let _ = self.power_tx.send(PowerCmd::TurnOff);
                } else {
                    self.scanning = true;
                    self.devices.clear();
                    let _ = self.power_tx.send(PowerCmd::TurnOn {
                        scan_gen: self.scan_gen,
                        handle,
                    });
                }
            }
            BtMsg::StartScan => {
                if !self.has_adapter || !self.enabled {
                    return;
                }
                self.status_notice = None;
                let handle = self.cancel_active_scan();
                let scan_gen = self.scan_gen;
                self.scanning = true;
                self.needs_list_rebuild.set(true);
                let s = sender.clone();
                thread::spawn(move || {
                    let _ = hw::wait_for_bluetooth_ready(Duration::from_secs(2));
                    run_scan_sequence(scan_gen, &handle, &s);
                });
            }
            BtMsg::CancelScan => {
                if self.scanning {
                    self.cancel_active_scan();
                    self.scanning = false;
                    self.needs_list_rebuild.set(true);
                }
            }
            BtMsg::ScanProgress(op_gen, devices) => {
                if op_gen != self.scan_gen || !self.enabled {
                    return;
                }
                self.devices = devices;
                self.needs_list_rebuild.set(true);
            }
            BtMsg::ScanFinished(op_gen, fresh) => {
                if op_gen != self.scan_gen {
                    return;
                }
                self.scanning = false;
                if !self.enabled {
                    self.devices.clear();
                    self.needs_list_rebuild.set(true);
                    return;
                }
                self.devices = fresh;
                self.needs_list_rebuild.set(true);
            }
            BtMsg::ConnectDevice(mac, is_conn, is_paired) => {
                if self.busy_macs.contains_key(&mac) {
                    return;
                }
                let status_lbl = if is_conn {
                    tr("󰑐 Disconnecting...", "󰑐 Отключение...")
                } else if !is_paired {
                    tr("󰑐 Pairing...", "󰑐 Сопряжение...")
                } else {
                    tr("󰑐 Connecting...", "󰑐 Подключение...")
                };
                self.busy_macs.insert(mac.clone(), status_lbl.to_string());
                if self.last_error.as_ref().is_some_and(|(m, _)| m == &mac) {
                    self.last_error = None;
                }
                self.needs_list_rebuild.set(true);

                let s = sender.clone();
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
                                tr("Failed to disconnect device", "Не удалось отключить устройство")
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
                                    tr("Paired, but connection failed", "Сопряжено, но не удалось подключиться")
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
                                tr("Connection failed", "Не удалось подключиться").to_string(),
                            );
                        }
                    }
                    let fresh = query_devices();
                    let _ = s.input_sender().send(BtMsg::DeviceActionFinished {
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
                self.busy_macs.remove(&mac);
                self.last_error = error.map(|e| (mac, e));
                if !self.enabled {
                    self.devices.clear();
                } else {
                    self.devices = devices;
                }
                self.needs_list_rebuild.set(true);
            }
            BtMsg::ToggleExpandDevice(mac) => {
                if self.expanded_mac.as_ref() == Some(&mac) {
                    self.expanded_mac = None;
                } else {
                    self.expanded_mac = Some(mac);
                    self.scroll_to_expanded.set(true);
                }
                self.needs_list_rebuild.set(true);
            }
            BtMsg::ToggleTrusted(mac, trust) => {
                if self.busy_macs.contains_key(&mac) {
                    return;
                }
                self.busy_macs.insert(
                    mac.clone(),
                    tr("󰑐 Updating...", "󰑐 Обновление...").to_string(),
                );
                self.needs_list_rebuild.set(true);
                let s = sender.clone();
                thread::spawn(move || {
                    let ok = hw::set_bluetooth_trusted(&mac, trust);
                    let fresh = query_devices();
                    let _ = s.input_sender().send(BtMsg::DeviceActionFinished {
                        mac,
                        devices: fresh,
                        error: if ok {
                            None
                        } else {
                            Some(
                                tr("Failed to update auto-connect", "Не удалось обновить автоподключение")
                                    .to_string(),
                            )
                        },
                    });
                });
            }
            BtMsg::ForgetDevice(mac) => {
                if self.busy_macs.contains_key(&mac) {
                    return;
                }
                self.expanded_mac = None;
                self.busy_macs.insert(
                    mac.clone(),
                    tr("󰑐 Forgetting...", "󰑐 Удаление...").to_string(),
                );
                self.needs_list_rebuild.set(true);
                let s = sender.clone();
                thread::spawn(move || {
                    let ok = hw::remove_bluetooth_device(&mac);
                    let fresh = query_devices();
                    let _ = s.input_sender().send(BtMsg::DeviceActionFinished {
                        mac,
                        devices: fresh,
                        error: if ok {
                            None
                        } else {
                            Some(
                                tr("Failed to remove device", "Не удалось удалить устройство")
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
                    self.status_notice = None;
                    (self.close_cb)();
                } else {
                    self.status_notice = Some(
                        tr(
                            "No Bluetooth manager found (blueman-manager / overskride)",
                            "Менеджер Bluetooth не найден (blueman-manager / overskride)",
                        )
                        .to_string(),
                    );
                }
            }
            BtMsg::Back => {
                self.cancel_active_scan();
                self.scanning = false;
                (self.nav_cb)("control");
            }
        }
    }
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
    sender: &ComponentSender<BluetoothModel>,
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

        let s_chev = sender.clone();
        let mac_chev = dev.mac.clone();
        chevron_btn.connect_clicked(move |_| {
            s_chev.input(BtMsg::ToggleExpandDevice(mac_chev.clone()));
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
            let s = sender.clone();
            let main_gesture = gtk4::GestureClick::new();
            main_gesture.set_button(gdk4::BUTTON_PRIMARY);
            main_gesture.connect_released(move |_, _, _, _| {
                s.input(BtMsg::ConnectDevice(mac.clone(), is_conn, is_paired));
            });
            main_box.add_controller(main_gesture);
        }

        // Right-click gesture (ПКМ) on the entire card -> toggle expand
        let s_right = sender.clone();
        let mac_right = dev.mac.clone();
        let right_gesture = gtk4::GestureClick::new();
        right_gesture.set_button(BUTTON_SECONDARY);
        right_gesture.connect_pressed(move |_, _, _, _| {
            s_right.input(BtMsg::ToggleExpandDevice(mac_right.clone()));
        });
        card.add_controller(right_gesture);

        // Integrated Accordion Drawer INSIDE the card (for ALL devices!)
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
                let s_trust = sender.clone();
                let mac_trust = dev.mac.clone();
                let cur_trust = dev.trusted;
                trust_btn.connect_clicked(move |_| {
                    s_trust.input(BtMsg::ToggleTrusted(mac_trust.clone(), !cur_trust));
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
                let s_forget = sender.clone();
                let mac_forget = dev.mac.clone();
                forget_btn.connect_clicked(move |_| {
                    s_forget.input(BtMsg::ForgetDevice(mac_forget.clone()));
                });
                drawer.append(&forget_btn);

                // 3. Connect / Disconnect chip
                if dev.connected {
                    let disc_btn = Button::with_label(tr("󰑐  Disconnect", "󰑐  Отключить"));
                    disc_btn.add_css_class("drawer-chip");
                    disc_btn.set_hexpand(true);
                    disc_btn.set_sensitive(!is_busy);
                    let s_d = sender.clone();
                    let m_d = dev.mac.clone();
                    disc_btn.connect_clicked(move |_| {
                        s_d.input(BtMsg::ConnectDevice(m_d.clone(), true, true));
                    });
                    drawer.append(&disc_btn);
                } else {
                    let conn_btn = Button::with_label(tr("󰄬  Connect", "󰄬  Подключить"));
                    conn_btn.add_css_class("drawer-chip");
                    conn_btn.set_hexpand(true);
                    conn_btn.set_sensitive(!is_busy);
                    let s_c = sender.clone();
                    let m_c = dev.mac.clone();
                    conn_btn.connect_clicked(move |_| {
                        s_c.input(BtMsg::ConnectDevice(m_c.clone(), false, true));
                    });
                    drawer.append(&conn_btn);
                }
            } else {
                // New/unpaired device
                let pair_btn = Button::with_label(tr("󰄬  Pair", "󰄬  Сопряжение"));
                pair_btn.add_css_class("drawer-chip");
                pair_btn.set_hexpand(true);
                pair_btn.set_sensitive(!is_busy);
                let s_p = sender.clone();
                let m_p = dev.mac.clone();
                pair_btn.connect_clicked(move |_| {
                    s_p.input(BtMsg::ConnectDevice(m_p.clone(), false, false));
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

pub fn build_bluetooth_view<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let init = BluetoothInit {
        nav_cb: std::boxed::Box::new(nav_cb),
        close_cb: std::boxed::Box::new(close_cb),
    };

    let controller = BluetoothModel::builder().launch(init).detach();
    let root = controller.widget().clone();
    (root, 380, 400, Box::new(controller))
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
        assert_eq!(parsed[0], ("AA:BB:CC:DD:EE:01".to_string(), "Sony WH-1000XM5".to_string()));
        assert_eq!(parsed[1], ("11:22:33:44:55:66".to_string(), "11-22-33-44-55-66".to_string()));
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
