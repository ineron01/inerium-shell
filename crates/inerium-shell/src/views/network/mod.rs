pub mod auth_form;
pub mod backend;
pub mod wifi_list;

pub use auth_form::AuthFormState;
pub use backend::{query_saved_wifi_connections, SavedConn, WifiAp};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{Align, Orientation, PolicyType};
use inerium_i18n::tr;
use relm4::prelude::*;

use auth_form::is_auth_input_valid;
use backend::{parse_cmd_output, query_wifi_networks_with_state};
use wifi_list::{is_open_security, populate_wifi_list};
use crate::hw;

pub struct NetworkModel {
    pub wifi_enabled: bool,
    pub is_scanning: bool,
    pub hotspot_active: bool,
    pub active_ssid: Option<String>,
    pub connecting_ssid: Option<String>,
    pub is_disconnecting: bool,
    pub wifi_toggle_target: Option<(bool, Instant)>,
    pub active_details: Option<hw::network::ActiveWifiDetails>,
    pub connectivity: hw::NetworkConnectivity,
    pub saved_connections: HashMap<String, SavedConn>,
    pub expanded_ssid: Option<String>,
    pub networks: Vec<WifiAp>,
    pub auth_state: Option<AuthFormState>,
    pub action_error: Option<String>,
    pub scan_gen: u64,
    pub connect_gen: u64,
    pub modal_held: bool,
    pub connect_in_flight: bool,
    pub syncing_switch: Rc<Cell<bool>>,
    pub needs_list_rebuild: Cell<bool>,
    pub nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    #[allow(dead_code)]
    pub close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

impl NetworkModel {
    fn sync_modal_lock(&mut self, active: bool) {
        if self.modal_held != active {
            self.modal_held = active;
            crate::set_modal_dialog_active(active);
        }
    }

    fn is_connecting_in_flight(&self) -> bool {
        self.is_disconnecting
            || self.connect_in_flight
            || self.connecting_ssid.is_some()
            || self.auth_state.as_ref().is_some_and(|a| a.is_connecting)
    }

    fn sync_active_network(&mut self) {
        let act = self.active_ssid.as_deref();
        let conn = self.connecting_ssid.as_deref();

        for net in &mut self.networks {
            let is_target_active = act == Some(&net.ssid);
            let is_target_connecting = conn == Some(&net.ssid);

            net.is_active = is_target_active;
            net.is_connecting = is_target_connecting;
            net.is_saved = self.saved_connections.contains_key(&net.ssid);
        }

        let prominent_ssid = act.or(conn);
        if let Some(target) = prominent_ssid
            && !self.networks.iter().any(|n| n.ssid == target)
        {
            let is_act = act == Some(target);
            let is_conn = conn == Some(target);
            self.networks.push(WifiAp {
                ssid: target.to_string(),
                signal: 100,
                security: String::new(),
                is_active: is_act,
                is_connecting: is_conn,
                is_saved: self.saved_connections.contains_key(target),
            });
        }

        self.networks.sort_by(|a, b| {
            let a_score = if a.is_active && !a.is_connecting { 3 } else if a.is_connecting { 2 } else if a.is_saved { 1 } else { 0 };
            let b_score = if b.is_active && !b.is_connecting { 3 } else if b.is_connecting { 2 } else if b.is_saved { 1 } else { 0 };
            b_score.cmp(&a_score)
                .then_with(|| b.signal.cmp(&a.signal))
        });
        self.needs_list_rebuild.set(true);
    }
}

#[derive(Debug)]
pub enum NetworkMsg {
    ToggleWifi(bool),
    StartRescan,
    InitialScanLoaded {
        generation: u64,
        wifi_enabled: bool,
        hotspot_active: bool,
        active_ssid: Option<String>,
        connecting_ssid: Option<String>,
        saved: HashMap<String, SavedConn>,
        networks: Vec<WifiAp>,
        active_details: Option<hw::ActiveWifiDetails>,
        connectivity: hw::NetworkConnectivity,
    },
    ScanProgress {
        generation: u64,
        networks: Vec<WifiAp>,
        saved: HashMap<String, SavedConn>,
        active_ssid: Option<String>,
        hotspot_active: bool,
    },
    RescanFinished {
        generation: u64,
        wifi_enabled: Option<bool>,
        networks: Vec<WifiAp>,
        saved: HashMap<String, SavedConn>,
        active_ssid: Option<String>,
        hotspot_active: bool,
    },
    PollStatus,
    StatusPolled {
        wifi_enabled: bool,
        ssid: Option<String>,
        connecting_ssid: Option<String>,
        hotspot: bool,
        details: Option<hw::ActiveWifiDetails>,
        connectivity: hw::NetworkConnectivity,
    },
    ToggleExpandAp(String),
    ToggleAutoconnect(String, bool),
    SavedConnectionsUpdated {
        saved: HashMap<String, SavedConn>,
        success: bool,
    },
    ForgetSavedNetwork(String),
    ForgetFinished {
        generation: u64,
        success: bool,
        networks: Vec<WifiAp>,
        saved: HashMap<String, SavedConn>,
        active_ssid: Option<String>,
        hotspot_active: bool,
    },
    SelectAp(WifiAp),
    OpenCaptivePortal,
    IdentityInput(String),
    PasswordInput(String),
    ToggleNoCaCert,
    SubmitAuth(String),
    ConnectFinished {
        generation: u64,
        ssid: String,
        success: bool,
        error: Option<String>,
        networks: Vec<WifiAp>,
        saved: HashMap<String, SavedConn>,
        active_ssid: Option<String>,
        active_details: Option<hw::ActiveWifiDetails>,
        hotspot_active: bool,
        connectivity: hw::NetworkConnectivity,
    },
    DisconnectFinished {
        generation: u64,
        networks: Vec<WifiAp>,
        saved: HashMap<String, SavedConn>,
        active_ssid: Option<String>,
        hotspot_active: bool,
        connectivity: hw::NetworkConnectivity,
    },
    StopHotspot,
    Back,
}

pub struct NetworkInit {
    pub nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    pub close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

fn fetch_wifi_scan_data(rescan: bool) -> (Vec<WifiAp>, HashMap<String, SavedConn>, Option<String>, bool) {
    let saved = query_saved_wifi_connections();
    let hs = hw::is_hotspot_active();
    let act = hw::get_active_wifi_ssid();
    let mut nets = query_wifi_networks_with_state(rescan, hs, act.as_deref(), &saved);
    for n in &mut nets {
        n.is_saved = saved.contains_key(&n.ssid);
    }
    (nets, saved, act, hs)
}

#[relm4::component(pub)]
impl SimpleComponent for NetworkModel {
    type Input = NetworkMsg;
    type Output = ();
    type Init = NetworkInit;

    view! {
        #[root]
        gtk4::Box {
            add_css_class: "popup-container",
            set_orientation: Orientation::Vertical,
            set_spacing: 10,
            set_size_request: (390, 420),

            // Header (Back, Title, Power switch)
            gtk4::Box {
                set_orientation: Orientation::Horizontal,
                set_spacing: 8,
                set_valign: Align::Center,

                gtk4::Button {
                    add_css_class: "back-btn",
                    set_label: tr("‹ Back", "‹ Назад"),
                    set_valign: Align::Center,
                    connect_clicked => NetworkMsg::Back,
                },

                gtk4::Label {
                    add_css_class: "cc-host",
                    set_label: tr("Wi-Fi & Networks", "Wi-Fi и сети"),
                    set_hexpand: true,
                    set_xalign: 0.0,
                    set_valign: Align::Center,
                },

                #[name = "pwr_switch"]
                gtk4::Switch {
                    set_active: model.wifi_enabled,
                    set_valign: Align::Center,
                    connect_state_set[sender, syncing_sw] => move |_, state| {
                        if !syncing_sw.get() {
                            sender.input(NetworkMsg::ToggleWifi(state));
                        }
                        glib::Propagation::Proceed
                    },
                },
            },

            // Subheader (AVAILABLE NETWORKS / HOTSPOT, Rescan button)
            gtk4::Box {
                set_orientation: Orientation::Horizontal,
                set_spacing: 8,

                #[name = "subhead_lbl"]
                gtk4::Label {
                    add_css_class: "cc-label",
                    set_xalign: 0.0,
                    set_hexpand: true,
                    #[watch]
                    set_label: if model.hotspot_active {
                        tr("HOTSPOT", "ТОЧКА ДОСТУПА")
                    } else {
                        tr("AVAILABLE NETWORKS", "ДОСТУПНЫЕ СЕТИ")
                    },
                },

                #[name = "rescan_btn"]
                gtk4::Button {
                    add_css_class: "cc-chip",
                    #[watch]
                    set_visible: !model.hotspot_active,
                    #[watch]
                    set_sensitive: model.wifi_enabled && !model.is_scanning,
                    #[watch]
                    set_label: if model.is_scanning {
                        tr("󰑐  Searching...", "󰑐  Поиск сетей...")
                    } else {
                        tr("󰑐  Refresh", "󰑐  Обновить")
                    },
                    connect_clicked => NetworkMsg::StartRescan,
                },
            },

            // Scrolled Network List
            #[name = "scroll_win"]
            gtk4::ScrolledWindow {
                add_css_class: "list-scroll",
                set_policy: (PolicyType::Never, PolicyType::External),
                set_overlay_scrolling: false,
                set_propagate_natural_height: false,
                set_min_content_height: 300,
                set_max_content_height: 300,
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
        let has_wifi = hw::network::has_wifi_device();
        let syncing_switch = Rc::new(Cell::new(false));
        let syncing_sw = syncing_switch.clone();
        let init_scan_gen = 1u64;

        let s_init = sender.clone();
        thread::spawn(move || {
            let wifi_enabled = hw::is_wifi_enabled();
            let hotspot_active = if wifi_enabled {
                hw::is_hotspot_active()
            } else {
                false
            };
            let conn_status = if wifi_enabled && !hotspot_active {
                hw::get_wifi_connection_status()
            } else {
                hw::network::WifiConnStatus {
                    active_ssid: None,
                    connecting_ssid: None,
                }
            };
            let saved = query_saved_wifi_connections();
            let mut nets = if wifi_enabled && !hotspot_active {
                query_wifi_networks_with_state(
                    false,
                    hotspot_active,
                    conn_status.active_ssid.as_deref(),
                    &saved,
                )
            } else {
                Vec::new()
            };
            for net in &mut nets {
                net.is_saved = saved.contains_key(&net.ssid);
            }
            let details = hw::network::get_active_wifi_details_for(
                hotspot_active,
                conn_status.active_ssid.as_deref(),
            );
            let connectivity = hw::get_network_connectivity();
            let _ = s_init.input_sender().send(NetworkMsg::InitialScanLoaded {
                generation: init_scan_gen,
                wifi_enabled,
                hotspot_active,
                active_ssid: conn_status.active_ssid,
                connecting_ssid: conn_status.connecting_ssid,
                saved,
                networks: nets,
                active_details: details,
                connectivity,
            });
        });

        let model = NetworkModel {
            wifi_enabled: has_wifi,
            is_scanning: has_wifi,
            hotspot_active: false,
            active_ssid: None,
            connecting_ssid: None,
            is_disconnecting: false,
            wifi_toggle_target: None,
            active_details: None,
            connectivity: hw::NetworkConnectivity::Unknown,
            saved_connections: HashMap::new(),
            expanded_ssid: None,
            networks: Vec::new(),
            auth_state: None,
            action_error: None,
            scan_gen: init_scan_gen,
            connect_gen: 0,
            modal_held: false,
            connect_in_flight: false,
            syncing_switch,
            needs_list_rebuild: Cell::new(false),
            nav_cb: init.nav_cb,
            close_cb: init.close_cb,
        };

        let widgets = view_output!();

        let _ = populate_wifi_list(
            &widgets.list_box,
            &model.networks,
            &model.saved_connections,
            model.active_details.as_ref(),
            model.connectivity,
            model.expanded_ssid.as_deref(),
            model.auth_state.as_ref(),
            model.action_error.as_deref(),
            model.hotspot_active,
            model.wifi_enabled,
            model.is_scanning,
            &sender,
        );

        let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let timer_map = timer_id.clone();
        let s_poll = sender.clone();
        root.connect_map(move |_| {
            if timer_map.borrow().is_none() {
                let s = s_poll.clone();
                let id = glib::timeout_add_local(Duration::from_millis(1000), move || {
                    if s.input_sender().send(NetworkMsg::PollStatus).is_err() {
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                });
                *timer_map.borrow_mut() = Some(id);
            }
        });
        root.connect_unmap(move |_| {
            if let Some(id) = timer_id.borrow_mut().take() {
                id.remove();
            }
        });

        ComponentParts { model, widgets }
    }

    fn post_view() {
        if pwr_switch.is_active() != self.wifi_enabled {
            self.syncing_switch.set(true);
            pwr_switch.set_active(self.wifi_enabled);
            self.syncing_switch.set(false);
        }

        if self.needs_list_rebuild.get() {
            self.needs_list_rebuild.set(false);
            let vadj = scroll_win.vadjustment();
            let prev_val = vadj.value();

            let exp_widget = populate_wifi_list(
                list_box,
                &self.networks,
                &self.saved_connections,
                self.active_details.as_ref(),
                self.connectivity,
                self.expanded_ssid.as_deref(),
                self.auth_state.as_ref(),
                self.action_error.as_deref(),
                self.hotspot_active,
                self.wifi_enabled,
                self.is_scanning,
                &sender,
            );

            let vadj_clone = vadj.clone();
            let scroll_win_clone = scroll_win.clone();
            glib::idle_add_local(move || {
                let max_val = (vadj_clone.upper() - vadj_clone.page_size()).max(0.0);
                if let Some(rect) = exp_widget.as_ref().and_then(|c| c.compute_bounds(&scroll_win_clone)) {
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
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        match msg {
            NetworkMsg::ToggleWifi(state) => {
                self.wifi_enabled = state;
                self.wifi_toggle_target = Some((state, Instant::now() + Duration::from_secs(3)));
                self.action_error = None;
                self.scan_gen += 1;
                let scan_gen = self.scan_gen;
                if !state {
                    self.is_scanning = false;
                    self.is_disconnecting = false;
                    self.connect_in_flight = false;
                    self.networks.clear();
                    self.active_ssid = None;
                    self.connecting_ssid = None;
                    self.expanded_ssid = None;
                    self.active_details = None;
                    self.auth_state = None;
                    self.connect_gen += 1;
                    self.sync_modal_lock(false);
                    self.needs_list_rebuild.set(true);
                    hw::toggle_wifi(false);
                } else {
                    self.is_scanning = true;
                    self.networks.clear();
                    self.needs_list_rebuild.set(true);
                    let s = sender.clone();
                    thread::spawn(move || {
                        let start = Instant::now();
                        hw::set_wifi_enabled_sync(true);

                        let ready = hw::wait_for_wifi_ready(Duration::from_secs(4));
                        if ready {
                            let (cached, saved, act, hs) = fetch_wifi_scan_data(false);
                            if !cached.is_empty() {
                                let _ = s.input_sender().send(NetworkMsg::ScanProgress {
                                    generation: scan_gen,
                                    networks: cached,
                                    saved,
                                    active_ssid: act,
                                    hotspot_active: hs,
                                });
                            }

                            let fresh_data = fetch_wifi_scan_data(true);
                            let min_scan_time = Duration::from_millis(1500);
                            let elapsed = start.elapsed();
                            if elapsed < min_scan_time {
                                thread::sleep(min_scan_time - elapsed);
                            }
                            let _ = s.input_sender().send(NetworkMsg::RescanFinished {
                                generation: scan_gen,
                                wifi_enabled: None,
                                networks: fresh_data.0,
                                saved: fresh_data.1,
                                active_ssid: fresh_data.2,
                                hotspot_active: fresh_data.3,
                            });
                        } else {
                            let _ = s.input_sender().send(NetworkMsg::RescanFinished {
                                generation: scan_gen,
                                wifi_enabled: None,
                                networks: Vec::new(),
                                saved: HashMap::new(),
                                active_ssid: None,
                                hotspot_active: false,
                            });
                        }
                    });
                }
            }
            NetworkMsg::StartRescan => {
                if !self.wifi_enabled {
                    return;
                }
                self.action_error = None;
                self.is_scanning = true;
                self.scan_gen += 1;
                let scan_gen = self.scan_gen;
                self.needs_list_rebuild.set(true);
                let s = sender.clone();
                thread::spawn(move || {
                    let start = Instant::now();
                    let _ = hw::wait_for_wifi_ready(Duration::from_secs(2));
                    let (fresh, saved, act, hs) = fetch_wifi_scan_data(true);
                    let min_scan_time = Duration::from_millis(1500);
                    let elapsed = start.elapsed();
                    if elapsed < min_scan_time {
                        thread::sleep(min_scan_time - elapsed);
                    }
                    let _ = s.input_sender().send(NetworkMsg::RescanFinished {
                        generation: scan_gen,
                        wifi_enabled: None,
                        networks: fresh,
                        saved,
                        active_ssid: act,
                        hotspot_active: hs,
                    });
                });
            }
            NetworkMsg::PollStatus => {
                static POLL_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
                if POLL_IN_FLIGHT.swap(true, Ordering::SeqCst) {
                    return;
                }
                struct PollGuard;
                impl Drop for PollGuard {
                    fn drop(&mut self) {
                        POLL_IN_FLIGHT.store(false, Ordering::SeqCst);
                    }
                }
                let s_poll = sender.clone();
                thread::spawn(move || {
                    let _guard = PollGuard;
                    let wifi_enabled = hw::is_wifi_enabled();
                    let hotspot = if wifi_enabled {
                        hw::is_hotspot_active()
                    } else {
                        false
                    };
                    let status = if wifi_enabled && !hotspot {
                        hw::get_wifi_connection_status()
                    } else {
                        hw::network::WifiConnStatus {
                            active_ssid: None,
                            connecting_ssid: None,
                        }
                    };
                    let details = hw::network::get_active_wifi_details_for(
                        hotspot,
                        status.active_ssid.as_deref(),
                    );
                    let connectivity = hw::get_network_connectivity();
                    let _ = s_poll.input_sender().send(NetworkMsg::StatusPolled {
                        wifi_enabled,
                        ssid: status.active_ssid,
                        connecting_ssid: status.connecting_ssid,
                        hotspot,
                        details,
                        connectivity,
                    });
                });
            }
            NetworkMsg::StatusPolled {
                wifi_enabled,
                ssid,
                connecting_ssid,
                hotspot,
                details,
                connectivity,
            } => {
                if let Some((target, until)) = self.wifi_toggle_target {
                    if wifi_enabled == target || Instant::now() >= until {
                        self.wifi_toggle_target = None;
                    } else if wifi_enabled != self.wifi_enabled {
                        return;
                    }
                }
                let wifi_changed = wifi_enabled != self.wifi_enabled;
                if wifi_changed {
                    self.wifi_enabled = wifi_enabled;
                    if !wifi_enabled {
                        self.is_scanning = false;
                        self.is_disconnecting = false;
                        self.networks.clear();
                        self.active_ssid = None;
                        self.connecting_ssid = None;
                        self.expanded_ssid = None;
                        self.active_details = None;
                        self.auth_state = None;
                        self.hotspot_active = false;
                        self.sync_modal_lock(false);
                        self.needs_list_rebuild.set(true);
                        return;
                    } else if !hotspot && !self.is_scanning && self.networks.is_empty() {
                        sender.input(NetworkMsg::StartRescan);
                    }
                }
                if !self.wifi_enabled {
                    self.sync_modal_lock(false);
                    return;
                }
                let effective_connecting = if self.connect_in_flight {
                    self.connecting_ssid.clone()
                } else {
                    connecting_ssid
                };
                let ssid_changed = ssid != self.active_ssid;
                let connecting_changed = effective_connecting != self.connecting_ssid;
                let hotspot_changed = hotspot != self.hotspot_active;
                let ip_changed = details.as_ref().map(|d| &d.ip) != self.active_details.as_ref().map(|d| &d.ip);
                let conn_changed = connectivity != self.connectivity;

                if wifi_changed || ssid_changed || connecting_changed || hotspot_changed || ip_changed || conn_changed {
                    self.active_ssid = ssid;
                    if !self.connect_in_flight {
                        self.connecting_ssid = effective_connecting;
                    }
                    self.hotspot_active = hotspot;
                    self.active_details = details;
                    self.connectivity = connectivity;
                    let editing_auth = self.auth_state.as_ref().is_some_and(|a| !a.is_connecting);
                    self.sync_active_network();
                    if editing_auth && !hotspot_changed && !wifi_changed {
                        self.needs_list_rebuild.set(false);
                    }
                    hw::notify_network_changed();
                }
            }
            NetworkMsg::ToggleExpandAp(ssid) => {
                self.action_error = None;
                if self.expanded_ssid.as_ref() == Some(&ssid) {
                    self.expanded_ssid = None;
                    self.auth_state = None;
                } else {
                    self.expanded_ssid = Some(ssid.clone());
                    if let Some(net) = self.networks.iter().find(|n| n.ssid == ssid) {
                        if !net.is_saved && !is_open_security(&net.security) {
                            let is_ent = net.security.contains("802.1X") || net.security.contains("EAP");
                            self.auth_state = Some(AuthFormState {
                                ssid: ssid.clone(),
                                security: net.security.clone(),
                                identity: String::new(),
                                password: String::new(),
                                no_ca_cert: true,
                                is_enterprise: is_ent,
                                error_msg: None,
                                is_connecting: false,
                            });
                        } else {
                            self.auth_state = None;
                        }
                    } else {
                        self.auth_state = None;
                    }
                }
                self.needs_list_rebuild.set(true);
                let modal_active = self
                    .auth_state
                    .as_ref()
                    .is_some_and(|a| !self.saved_connections.contains_key(&a.ssid));
                self.sync_modal_lock(modal_active);
            }
            NetworkMsg::ToggleAutoconnect(uuid, enable) => {
                self.action_error = None;
                let s = sender.clone();
                thread::spawn(move || {
                    let success = hw::set_connection_autoconnect(&uuid, enable);
                    let fresh_saved = query_saved_wifi_connections();
                    let _ = s.input_sender().send(NetworkMsg::SavedConnectionsUpdated {
                        saved: fresh_saved,
                        success,
                    });
                });
            }
            NetworkMsg::SavedConnectionsUpdated { saved, success } => {
                self.saved_connections = saved;
                for net in &mut self.networks {
                    net.is_saved = self.saved_connections.contains_key(&net.ssid);
                }
                if !success {
                    self.action_error = Some(
                        tr(
                            "󰅖 Failed to update autoconnect setting",
                            "󰅖 Не удалось изменить настройку автоподключения",
                        )
                        .to_string(),
                    );
                }
                self.needs_list_rebuild.set(true);
            }
            NetworkMsg::ForgetSavedNetwork(uuid) => {
                self.action_error = None;
                self.expanded_ssid = None;
                self.auth_state = None;
                self.scan_gen += 1;
                let scan_gen = self.scan_gen;
                self.sync_modal_lock(false);
                let s = sender.clone();
                thread::spawn(move || {
                    let success = hw::delete_connection(&uuid);
                    let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                    let _ = s.input_sender().send(NetworkMsg::ForgetFinished {
                        generation: scan_gen,
                        success,
                        networks: fresh,
                        saved,
                        active_ssid: act,
                        hotspot_active: hs,
                    });
                });
            }
            NetworkMsg::ForgetFinished {
                generation,
                success,
                networks,
                saved,
                active_ssid,
                hotspot_active,
            } => {
                if generation != self.scan_gen || !self.wifi_enabled {
                    return;
                }
                if !success {
                    self.action_error = Some(
                        tr(
                            "󰅖 Failed to forget saved network",
                            "󰅖 Не удалось удалить сохранённую сеть",
                        )
                        .to_string(),
                    );
                }
                self.saved_connections = saved;
                self.active_ssid = active_ssid;
                self.hotspot_active = hotspot_active;
                self.networks = networks;
                self.sync_active_network();
            }
            NetworkMsg::InitialScanLoaded {
                generation,
                wifi_enabled,
                hotspot_active,
                active_ssid,
                connecting_ssid,
                saved,
                networks,
                active_details,
                connectivity,
            } => {
                if generation != self.scan_gen {
                    return;
                }
                self.is_scanning = false;
                self.wifi_enabled = wifi_enabled;
                self.hotspot_active = hotspot_active;
                if !wifi_enabled {
                    self.networks.clear();
                    self.active_ssid = None;
                    self.connecting_ssid = None;
                    self.active_details = None;
                    self.saved_connections = saved;
                    self.connectivity = connectivity;
                    self.needs_list_rebuild.set(true);
                    return;
                }
                self.active_ssid = active_ssid;
                self.connecting_ssid = connecting_ssid;
                self.saved_connections = saved;
                self.active_details = active_details;
                self.connectivity = connectivity;
                self.networks = networks;
                self.sync_active_network();
            }
            NetworkMsg::ScanProgress {
                generation,
                networks,
                saved,
                active_ssid,
                hotspot_active,
            } => {
                if generation != self.scan_gen || !self.wifi_enabled {
                    return;
                }
                self.saved_connections = saved;
                self.active_ssid = active_ssid;
                self.hotspot_active = hotspot_active;
                self.networks = networks;
                self.sync_active_network();
            }
            NetworkMsg::RescanFinished {
                generation,
                wifi_enabled,
                networks,
                saved,
                active_ssid,
                hotspot_active,
            } => {
                if generation != self.scan_gen {
                    return;
                }
                if let Some(enabled) = wifi_enabled {
                    self.wifi_enabled = enabled;
                }
                self.is_scanning = false;
                if !self.wifi_enabled {
                    self.networks.clear();
                    self.active_ssid = None;
                    self.sync_active_network();
                    return;
                }
                self.saved_connections = saved;
                self.active_ssid = active_ssid;
                self.hotspot_active = hotspot_active;
                self.networks = networks;
                self.sync_active_network();
            }
            NetworkMsg::SelectAp(net) => {
                if self.is_connecting_in_flight() {
                    return;
                }
                self.action_error = None;
                if net.is_active {
                    self.is_disconnecting = true;
                    self.connect_gen += 1;
                    let connect_gen = self.connect_gen;
                    let s_fin = sender.clone();
                    let ssid = net.ssid.clone();
                    thread::spawn(move || {
                        if let Some(uuid) = hw::network::find_wifi_connection_uuid_by_ssid(&ssid) {
                            let _ = hw::network::run_nmcli(10, &["connection", "down", "uuid", &uuid]);
                        } else {
                            let _ = hw::network::run_nmcli(10, &["connection", "down", "id", &ssid]);
                        }
                        let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                        let connectivity = hw::get_network_connectivity();
                        let _ = s_fin.input_sender().send(NetworkMsg::DisconnectFinished {
                            generation: connect_gen,
                            networks: fresh,
                            saved,
                            active_ssid: act,
                            hotspot_active: hs,
                            connectivity,
                        });
                    });
                } else if net.is_saved {
                    self.connect_gen += 1;
                    let connect_gen = self.connect_gen;
                    let s_fin = sender.clone();
                    let ssid = net.ssid.clone();
                    self.connect_in_flight = true;
                    self.connecting_ssid = Some(ssid.clone());
                    self.sync_active_network();
                    thread::spawn(move || {
                        let res = if let Some(uuid) = hw::network::find_wifi_connection_uuid_by_ssid(&ssid) {
                            hw::network::run_nmcli(18, &["--wait", "15", "connection", "up", "uuid", &uuid])
                        } else {
                            hw::network::run_nmcli(18, &["--wait", "15", "connection", "up", "id", &ssid])
                        };
                        let (success, err_msg) = parse_cmd_output(res);
                        let connectivity = if success {
                            hw::refresh_network_connectivity()
                        } else {
                            hw::get_network_connectivity()
                        };
                        let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                        let active_details = hw::network::get_active_wifi_details_for(hs, act.as_deref());
                        let _ = s_fin.input_sender().send(NetworkMsg::ConnectFinished {
                            generation: connect_gen,
                            ssid,
                            success,
                            error: if !success { Some(err_msg) } else { None },
                            networks: fresh,
                            saved,
                            active_ssid: act,
                            active_details,
                            hotspot_active: hs,
                            connectivity,
                        });
                    });
                } else if !is_open_security(&net.security) {
                    let ssid = net.ssid.clone();
                    sender.input(NetworkMsg::ToggleExpandAp(ssid));
                } else {
                    self.connect_gen += 1;
                    let connect_gen = self.connect_gen;
                    let s_fin = sender.clone();
                    let ssid = net.ssid.clone();
                    self.connect_in_flight = true;
                    self.connecting_ssid = Some(ssid.clone());
                    self.sync_active_network();
                    thread::spawn(move || {
                        let (success, err_msg) = match hw::network::connect_open_wifi(&ssid) {
                            Ok(()) => (true, String::new()),
                            Err(e) => (false, e),
                        };
                        let connectivity = if success {
                            hw::refresh_network_connectivity()
                        } else {
                            hw::get_network_connectivity()
                        };
                        let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                        let active_details = hw::network::get_active_wifi_details_for(hs, act.as_deref());
                        let _ = s_fin.input_sender().send(NetworkMsg::ConnectFinished {
                            generation: connect_gen,
                            ssid,
                            success,
                            error: if !success { Some(err_msg) } else { None },
                            networks: fresh,
                            saved,
                            active_ssid: act,
                            active_details,
                            hotspot_active: hs,
                            connectivity,
                        });
                    });
                }
            }
            NetworkMsg::OpenCaptivePortal => {
                hw::open_captive_portal();
            }
            NetworkMsg::IdentityInput(text) => {
                if let Some(ref mut auth) = self.auth_state {
                    auth.identity = text;
                    auth.error_msg = None;
                }
            }
            NetworkMsg::PasswordInput(text) => {
                if let Some(ref mut auth) = self.auth_state {
                    auth.password = text;
                    auth.error_msg = None;
                }
            }
            NetworkMsg::ToggleNoCaCert => {
                if let Some(ref mut auth) = self.auth_state {
                    auth.no_ca_cert = !auth.no_ca_cert;
                }
            }
            NetworkMsg::SubmitAuth(ssid) => {
                if self.is_connecting_in_flight() {
                    return;
                }
                let Some(ref mut auth) = self.auth_state else {
                    return;
                };
                if auth.ssid != ssid
                    || auth.is_connecting
                    || !is_auth_input_valid(auth.is_enterprise, &auth.identity, &auth.password)
                {
                    return;
                }
                auth.is_connecting = true;
                auth.error_msg = None;
                self.action_error = None;
                self.connect_gen += 1;
                let connect_gen = self.connect_gen;
                self.connect_in_flight = true;
                self.connecting_ssid = Some(ssid.clone());
                self.needs_list_rebuild.set(true);

                let is_ent = auth.is_enterprise;
                let security = auth.security.clone();
                let identity = auth.identity.clone();
                let pass = auth.password.clone();
                let no_ca = auth.no_ca_cert;
                let s_fin = sender.clone();
                let ssid_task = ssid;

                thread::spawn(move || {
                    let (success, err_msg) = if is_ent {
                        match hw::connect_enterprise_wifi(&ssid_task, &identity, &pass, no_ca) {
                            Ok(()) => (true, String::new()),
                            Err(e) => (false, e),
                        }
                    } else {
                        match hw::network::connect_psk_wifi(&ssid_task, &pass, &security) {
                            Ok(()) => (true, String::new()),
                            Err(e) => (false, e),
                        }
                    };
                    let connectivity = if success {
                        hw::refresh_network_connectivity()
                    } else {
                        hw::get_network_connectivity()
                    };
                    let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                    let active_details = hw::network::get_active_wifi_details_for(hs, act.as_deref());
                    let _ = s_fin.input_sender().send(NetworkMsg::ConnectFinished {
                        generation: connect_gen,
                        ssid: ssid_task,
                        success,
                        error: if !success { Some(err_msg) } else { None },
                        networks: fresh,
                        saved,
                        active_ssid: act,
                        active_details,
                        hotspot_active: hs,
                        connectivity,
                    });
                });
            }
            NetworkMsg::ConnectFinished {
                generation,
                ssid,
                success,
                error,
                networks,
                saved,
                active_ssid,
                active_details,
                hotspot_active,
                connectivity,
            } => {
                if generation != self.connect_gen {
                    return;
                }
                self.connect_in_flight = false;
                if !self.wifi_enabled {
                    self.sync_modal_lock(false);
                    return;
                }
                self.saved_connections = saved;
                self.active_ssid = active_ssid;
                self.active_details = active_details;
                self.hotspot_active = hotspot_active;
                self.connectivity = connectivity;
                self.networks = networks;
                self.connecting_ssid = None;
                self.sync_active_network();
                hw::notify_network_changed();
                if success {
                    self.expanded_ssid = if connectivity == hw::NetworkConnectivity::Portal {
                        Some(ssid)
                    } else {
                        None
                    };
                    self.auth_state = None;
                } else {
                    let err_text = error.unwrap_or_else(|| {
                        tr("Connection error", "Ошибка подключения").to_string()
                    });
                    let clean = err_text
                        .trim_start_matches("Error: ")
                        .trim_start_matches("Ошибка: ");
                    self.expanded_ssid = Some(ssid.clone());
                    update_auth_state_on_failure(&mut self.auth_state, &ssid, &self.networks, clean);
                }
                self.needs_list_rebuild.set(true);
                let modal_active = self
                    .auth_state
                    .as_ref()
                    .is_some_and(|a| !self.saved_connections.contains_key(&a.ssid));
                self.sync_modal_lock(modal_active);
            }
            NetworkMsg::DisconnectFinished {
                generation,
                networks,
                saved,
                active_ssid,
                hotspot_active,
                connectivity,
            } => {
                if generation != self.connect_gen {
                    return;
                }
                self.is_disconnecting = false;
                if !self.wifi_enabled {
                    return;
                }
                self.saved_connections = saved;
                self.active_ssid = active_ssid;
                self.active_details = None;
                self.hotspot_active = hotspot_active;
                self.connectivity = connectivity;
                self.networks = networks;
                self.connecting_ssid = None;
                self.sync_active_network();
                hw::notify_network_changed();
            }
            NetworkMsg::StopHotspot => {
                self.scan_gen += 1;
                let scan_gen = self.scan_gen;
                let s_fin = sender.clone();
                thread::spawn(move || {
                    let bin = hw::home_dir().join(".local/bin/inerium-hotspot");
                    let mut cmd = if bin.exists() {
                        Command::new(bin)
                    } else {
                        Command::new("inerium-hotspot")
                    };
                    let _ = cmd
                        .arg("stop")
                        .stdin(std::process::Stdio::null())
                        .output();
                    let wifi_enabled = hw::is_wifi_enabled();
                    let (fresh, saved, act, hs) = if wifi_enabled {
                        fetch_wifi_scan_data(false)
                    } else {
                        (Vec::new(), query_saved_wifi_connections(), None, false)
                    };
                    let _ = s_fin.input_sender().send(NetworkMsg::RescanFinished {
                        generation: scan_gen,
                        wifi_enabled: Some(wifi_enabled),
                        networks: fresh,
                        saved,
                        active_ssid: act,
                        hotspot_active: hs,
                    });
                });
            }
            NetworkMsg::Back => {
                self.sync_modal_lock(false);
                (self.nav_cb)("control");
            }
        }
    }
}

impl Drop for NetworkModel {
    fn drop(&mut self) {
        self.sync_modal_lock(false);
    }
}

fn update_auth_state_on_failure(
    auth_state: &mut Option<AuthFormState>,
    ssid: &str,
    networks: &[WifiAp],
    clean_err: &str,
) {
    if let Some(auth) = auth_state.as_mut()
        && auth.ssid == ssid
    {
        auth.is_connecting = false;
        auth.error_msg = Some(format!("󰅖 {}", clean_err));
    } else {
        let net_opt = networks.iter().find(|n| n.ssid == ssid);
        let is_ent = net_opt
            .map(|n| n.security.contains("802.1X") || n.security.contains("EAP"))
            .unwrap_or(false);
        let security = net_opt.map(|n| n.security.clone()).unwrap_or_default();
        *auth_state = Some(AuthFormState {
            ssid: ssid.to_string(),
            security,
            identity: String::new(),
            password: String::new(),
            no_ca_cert: true,
            is_enterprise: is_ent,
            error_msg: Some(format!("󰅖 {}", clean_err)),
            is_connecting: false,
        });
    }
}

pub fn build_network_view<FNav, FClose>(
    nav_cb: FNav,
    close_cb: FClose,
) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FNav: Fn(&str) + 'static + Clone,
    FClose: Fn() + 'static + Clone,
{
    let init = NetworkInit {
        nav_cb: std::boxed::Box::new(nav_cb),
        close_cb: std::boxed::Box::new(close_cb),
    };

    let controller = NetworkModel::builder().launch(init).detach();
    let root = controller.widget().clone();
    (root, 390, 420, Box::new(controller))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_retry_path_and_auth_state_isolation_by_ssid() {
        let nets = vec![
            WifiAp {
                ssid: "NetA".to_string(),
                signal: 80,
                security: "WPA2".to_string(),
                is_active: false,
                is_connecting: false,
                is_saved: false,
            },
            WifiAp {
                ssid: "EduNet".to_string(),
                signal: 70,
                security: "WPA2 802.1X".to_string(),
                is_active: false,
                is_connecting: false,
                is_saved: false,
            },
        ];

        // Same SSID preserves entered credentials and clears is_connecting
        let mut state = Some(AuthFormState {
            ssid: "NetA".to_string(),
            security: "WPA2".to_string(),
            identity: String::new(),
            password: "wrongpassword".to_string(),
            no_ca_cert: true,
            is_enterprise: false,
            error_msg: None,
            is_connecting: true,
        });
        update_auth_state_on_failure(&mut state, "NetA", &nets, "Secrets were required");
        let a = state.as_ref().unwrap();
        assert_eq!(a.ssid, "NetA");
        assert_eq!(a.password, "wrongpassword");
        assert!(!a.is_connecting);
        assert!(a.error_msg.as_deref().unwrap().contains("Secrets were required"));

        // Different SSID replaces auth_state cleanly without leaking NetA's password
        update_auth_state_on_failure(&mut state, "EduNet", &nets, "Auth failed");
        let b = state.as_ref().unwrap();
        assert_eq!(b.ssid, "EduNet");
        assert!(b.password.is_empty());
        assert!(b.is_enterprise);
        assert!(!b.is_connecting);
    }

    #[test]
    fn test_is_open_security() {
        assert!(is_open_security(""));
        assert!(is_open_security("--"));
        assert!(is_open_security(" -- "));
        assert!(!is_open_security("WPA2"));
    }
}
