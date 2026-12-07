#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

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
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{Align, Orientation, PolicyType};
use inerium_i18n::tr;

use auth_form::is_auth_input_valid;
use backend::{parse_cmd_output, query_wifi_networks_with_state};
use wifi_list::{is_open_security, populate_wifi_list};
use crate::hw;

struct ViewWidgets {
    pwr_switch: gtk4::Switch,
    subhead_lbl: gtk4::Label,
    rescan_btn: gtk4::Button,
    scroll_win: gtk4::ScrolledWindow,
    list_box: gtk4::Box,
}

struct NetworkState {
    wifi_enabled: bool,
    is_scanning: bool,
    hotspot_active: bool,
    active_ssid: Option<String>,
    connecting_ssid: Option<String>,
    is_disconnecting: bool,
    wifi_toggle_target: Option<(bool, Instant)>,
    active_details: Option<hw::network::ActiveWifiDetails>,
    connectivity: hw::NetworkConnectivity,
    saved_connections: HashMap<String, SavedConn>,
    expanded_ssid: Option<String>,
    networks: Vec<WifiAp>,
    auth_state: Option<AuthFormState>,
    action_error: Option<String>,
    scan_gen: u64,
    connect_gen: u64,
    modal_held: bool,
    connect_in_flight: bool,
    poll_in_flight: Arc<AtomicBool>,
    syncing_switch: Rc<Cell<bool>>,
    needs_list_rebuild: Cell<bool>,
    nav_cb: std::boxed::Box<dyn Fn(&str) + 'static>,
    #[allow(dead_code)]
    close_cb: std::boxed::Box<dyn Fn() + 'static>,
}

impl NetworkState {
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

fn sync_header_ui(widgets: &ViewWidgets, state: &NetworkState) {
    if widgets.pwr_switch.is_active() != state.wifi_enabled {
        state.syncing_switch.set(true);
        widgets.pwr_switch.set_active(state.wifi_enabled);
        state.syncing_switch.set(false);
    }

    widgets.subhead_lbl.set_label(if state.hotspot_active {
        tr("HOTSPOT", "ТОЧКА ДОСТУПА")
    } else {
        tr("AVAILABLE NETWORKS", "ДОСТУПНЫЕ СЕТИ")
    });

    widgets.rescan_btn.set_visible(!state.hotspot_active);
    widgets
        .rescan_btn
        .set_sensitive(state.wifi_enabled && !state.is_scanning);
    widgets.rescan_btn.set_label(if state.is_scanning {
        tr("󰑐  Searching...", "󰑐  Поиск сетей...")
    } else {
        tr("󰑐  Refresh", "󰑐  Обновить")
    });
}

fn flush_list_rebuild(
    widgets: &ViewWidgets,
    state: &NetworkState,
    tx: &async_channel::Sender<NetworkMsg>,
) {
    if !state.needs_list_rebuild.get() {
        return;
    }
    state.needs_list_rebuild.set(false);
    let vadj = widgets.scroll_win.vadjustment();
    let prev_val = vadj.value();

    let exp_widget = populate_wifi_list(
        &widgets.list_box,
        &state.networks,
        &state.saved_connections,
        state.active_details.as_ref(),
        state.connectivity,
        state.expanded_ssid.as_deref(),
        state.auth_state.as_ref(),
        state.action_error.as_deref(),
        state.hotspot_active,
        state.wifi_enabled,
        state.is_scanning,
        tx,
    );

    let vadj_weak = vadj.downgrade();
    let scroll_weak = widgets.scroll_win.downgrade();
    let exp_weak = exp_widget.map(|w| w.downgrade());
    glib::idle_add_local_once(move || {
        let Some(vadj) = vadj_weak.upgrade() else {
            return;
        };
        let max_val = (vadj.upper() - vadj.page_size()).max(0.0);
        if let Some(scroll_win) = scroll_weak.upgrade()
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

fn handle_network_msg(
    state: &mut NetworkState,
    msg: NetworkMsg,
    tx: &async_channel::Sender<NetworkMsg>,
) {
    match msg {
            NetworkMsg::ToggleWifi(state_on) => {
                state.wifi_enabled = state_on;
                state.wifi_toggle_target = Some((state_on, Instant::now() + Duration::from_secs(3)));
                state.action_error = None;
                state.scan_gen += 1;
                let scan_gen = state.scan_gen;
                if !state_on {
                    state.is_scanning = false;
                    state.is_disconnecting = false;
                    state.connect_in_flight = false;
                    state.networks.clear();
                    state.active_ssid = None;
                    state.connecting_ssid = None;
                    state.expanded_ssid = None;
                    state.active_details = None;
                    state.auth_state = None;
                    state.connect_gen += 1;
                    state.sync_modal_lock(false);
                    state.needs_list_rebuild.set(true);
                    hw::toggle_wifi(false);
                } else {
                    state.is_scanning = true;
                    state.networks.clear();
                    state.needs_list_rebuild.set(true);
                    let tx_bg = tx.clone();
                    thread::spawn(move || {
                        let start = Instant::now();
                        hw::set_wifi_enabled_sync(true);

                        let ready = hw::wait_for_wifi_ready(Duration::from_secs(4));
                        if ready {
                            let (cached, saved, act, hs) = fetch_wifi_scan_data(false);
                            if !cached.is_empty() {
                                let _ = tx_bg.try_send(NetworkMsg::ScanProgress {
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
                            let _ = tx_bg.try_send(NetworkMsg::RescanFinished {
                                generation: scan_gen,
                                wifi_enabled: None,
                                networks: fresh_data.0,
                                saved: fresh_data.1,
                                active_ssid: fresh_data.2,
                                hotspot_active: fresh_data.3,
                            });
                        } else {
                            let _ = tx_bg.try_send(NetworkMsg::RescanFinished {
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
                if !state.wifi_enabled {
                    return;
                }
                state.action_error = None;
                state.is_scanning = true;
                state.scan_gen += 1;
                let scan_gen = state.scan_gen;
                state.needs_list_rebuild.set(true);
                let tx_bg = tx.clone();
                thread::spawn(move || {
                    let start = Instant::now();
                    let _ = hw::wait_for_wifi_ready(Duration::from_secs(2));
                    let (fresh, saved, act, hs) = fetch_wifi_scan_data(true);
                    let min_scan_time = Duration::from_millis(1500);
                    let elapsed = start.elapsed();
                    if elapsed < min_scan_time {
                        thread::sleep(min_scan_time - elapsed);
                    }
                    let _ = tx_bg.try_send(NetworkMsg::RescanFinished {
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
                if state.poll_in_flight.swap(true, Ordering::SeqCst) {
                    return;
                }
                struct PollGuard(Arc<AtomicBool>);
                impl Drop for PollGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::SeqCst);
                    }
                }
                let flag = Arc::clone(&state.poll_in_flight);
                let tx_poll = tx.clone();
                thread::spawn(move || {
                    let _guard = PollGuard(flag);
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
                    let _ = tx_poll.try_send(NetworkMsg::StatusPolled {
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
                if let Some((target, until)) = state.wifi_toggle_target {
                    if wifi_enabled == target || Instant::now() >= until {
                        state.wifi_toggle_target = None;
                    } else if wifi_enabled != state.wifi_enabled {
                        return;
                    }
                }
                let wifi_changed = wifi_enabled != state.wifi_enabled;
                if wifi_changed {
                    state.wifi_enabled = wifi_enabled;
                    if !wifi_enabled {
                        state.is_scanning = false;
                        state.is_disconnecting = false;
                        state.networks.clear();
                        state.active_ssid = None;
                        state.connecting_ssid = None;
                        state.expanded_ssid = None;
                        state.active_details = None;
                        state.auth_state = None;
                        state.hotspot_active = false;
                        state.sync_modal_lock(false);
                        state.needs_list_rebuild.set(true);
                        return;
                    } else if !hotspot && !state.is_scanning && state.networks.is_empty() {
                        let _ = tx.try_send(NetworkMsg::StartRescan);
                    }
                }
                if !state.wifi_enabled {
                    state.sync_modal_lock(false);
                    return;
                }
                let effective_connecting = if state.connect_in_flight {
                    state.connecting_ssid.clone()
                } else {
                    connecting_ssid
                };
                let ssid_changed = ssid != state.active_ssid;
                let connecting_changed = effective_connecting != state.connecting_ssid;
                let hotspot_changed = hotspot != state.hotspot_active;
                let ip_changed = details.as_ref().map(|d| &d.ip) != state.active_details.as_ref().map(|d| &d.ip);
                let conn_changed = connectivity != state.connectivity;

                if wifi_changed || ssid_changed || connecting_changed || hotspot_changed || ip_changed || conn_changed {
                    state.active_ssid = ssid;
                    if !state.connect_in_flight {
                        state.connecting_ssid = effective_connecting;
                    }
                    state.hotspot_active = hotspot;
                    state.active_details = details;
                    state.connectivity = connectivity;
                    let editing_auth = state.auth_state.as_ref().is_some_and(|a| !a.is_connecting);
                    state.sync_active_network();
                    if editing_auth && !hotspot_changed && !wifi_changed {
                        state.needs_list_rebuild.set(false);
                    }
                    hw::notify_network_changed();
                }
            }
            NetworkMsg::ToggleExpandAp(ssid) => {
                state.action_error = None;
                if state.expanded_ssid.as_ref() == Some(&ssid) {
                    state.expanded_ssid = None;
                    state.auth_state = None;
                } else {
                    state.expanded_ssid = Some(ssid.clone());
                    if let Some(net) = state.networks.iter().find(|n| n.ssid == ssid) {
                        if !net.is_saved && !is_open_security(&net.security) {
                            let is_ent = net.security.contains("802.1X") || net.security.contains("EAP");
                            state.auth_state = Some(AuthFormState {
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
                            state.auth_state = None;
                        }
                    } else {
                        state.auth_state = None;
                    }
                }
                state.needs_list_rebuild.set(true);
                let modal_active = state
                    .auth_state
                    .as_ref()
                    .is_some_and(|a| !state.saved_connections.contains_key(&a.ssid));
                state.sync_modal_lock(modal_active);
            }
            NetworkMsg::ToggleAutoconnect(uuid, enable) => {
                state.action_error = None;
                let tx_bg = tx.clone();
                thread::spawn(move || {
                    let success = hw::set_connection_autoconnect(&uuid, enable);
                    let fresh_saved = query_saved_wifi_connections();
                    let _ = tx_bg.try_send(NetworkMsg::SavedConnectionsUpdated {
                        saved: fresh_saved,
                        success,
                    });
                });
            }
            NetworkMsg::SavedConnectionsUpdated { saved, success } => {
                state.saved_connections = saved;
                for net in &mut state.networks {
                    net.is_saved = state.saved_connections.contains_key(&net.ssid);
                }
                if !success {
                    state.action_error = Some(
                        tr(
                            "󰅖 Failed to update autoconnect setting",
                            "󰅖 Не удалось изменить настройку автоподключения",
                        )
                        .to_string(),
                    );
                }
                state.needs_list_rebuild.set(true);
            }
            NetworkMsg::ForgetSavedNetwork(uuid) => {
                state.action_error = None;
                state.expanded_ssid = None;
                state.auth_state = None;
                state.scan_gen += 1;
                let scan_gen = state.scan_gen;
                state.sync_modal_lock(false);
                let tx_bg = tx.clone();
                thread::spawn(move || {
                    let success = hw::delete_connection(&uuid);
                    let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                    let _ = tx_bg.try_send(NetworkMsg::ForgetFinished {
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
                if generation != state.scan_gen || !state.wifi_enabled {
                    return;
                }
                if !success {
                    state.action_error = Some(
                        tr(
                            "󰅖 Failed to forget saved network",
                            "󰅖 Не удалось удалить сохранённую сеть",
                        )
                        .to_string(),
                    );
                }
                state.saved_connections = saved;
                state.active_ssid = active_ssid;
                state.hotspot_active = hotspot_active;
                state.networks = networks;
                state.sync_active_network();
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
                if generation != state.scan_gen {
                    return;
                }
                state.is_scanning = false;
                state.wifi_enabled = wifi_enabled;
                state.hotspot_active = hotspot_active;
                if !wifi_enabled {
                    state.networks.clear();
                    state.active_ssid = None;
                    state.connecting_ssid = None;
                    state.active_details = None;
                    state.saved_connections = saved;
                    state.connectivity = connectivity;
                    state.needs_list_rebuild.set(true);
                    return;
                }
                state.active_ssid = active_ssid;
                state.connecting_ssid = connecting_ssid;
                state.saved_connections = saved;
                state.active_details = active_details;
                state.connectivity = connectivity;
                state.networks = networks;
                state.sync_active_network();
            }
            NetworkMsg::ScanProgress {
                generation,
                networks,
                saved,
                active_ssid,
                hotspot_active,
            } => {
                if generation != state.scan_gen || !state.wifi_enabled {
                    return;
                }
                state.saved_connections = saved;
                state.active_ssid = active_ssid;
                state.hotspot_active = hotspot_active;
                state.networks = networks;
                state.sync_active_network();
            }
            NetworkMsg::RescanFinished {
                generation,
                wifi_enabled,
                networks,
                saved,
                active_ssid,
                hotspot_active,
            } => {
                if generation != state.scan_gen {
                    return;
                }
                if let Some(enabled) = wifi_enabled {
                    state.wifi_enabled = enabled;
                }
                state.is_scanning = false;
                if !state.wifi_enabled {
                    state.networks.clear();
                    state.active_ssid = None;
                    state.sync_active_network();
                    return;
                }
                state.saved_connections = saved;
                state.active_ssid = active_ssid;
                state.hotspot_active = hotspot_active;
                state.networks = networks;
                state.sync_active_network();
            }
            NetworkMsg::SelectAp(net) => {
                if state.is_connecting_in_flight() {
                    return;
                }
                state.action_error = None;
                if net.is_active {
                    state.is_disconnecting = true;
                    state.connect_gen += 1;
                    let connect_gen = state.connect_gen;
                    let tx_fin = tx.clone();
                    let ssid = net.ssid.clone();
                    thread::spawn(move || {
                        if let Some(uuid) = hw::network::find_wifi_connection_uuid_by_ssid(&ssid) {
                            let _ = hw::network::run_nmcli(10, &["connection", "down", "uuid", &uuid]);
                        } else {
                            let _ = hw::network::run_nmcli(10, &["connection", "down", "id", &ssid]);
                        }
                        let (fresh, saved, act, hs) = fetch_wifi_scan_data(false);
                        let connectivity = hw::get_network_connectivity();
                        let _ = tx_fin.try_send(NetworkMsg::DisconnectFinished {
                            generation: connect_gen,
                            networks: fresh,
                            saved,
                            active_ssid: act,
                            hotspot_active: hs,
                            connectivity,
                        });
                    });
                } else if net.is_saved {
                    state.connect_gen += 1;
                    let connect_gen = state.connect_gen;
                    let tx_fin = tx.clone();
                    let ssid = net.ssid.clone();
                    state.connect_in_flight = true;
                    state.connecting_ssid = Some(ssid.clone());
                    state.sync_active_network();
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
                        let _ = tx_fin.try_send(NetworkMsg::ConnectFinished {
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
                    let _ = tx.try_send(NetworkMsg::ToggleExpandAp(ssid));
                } else {
                    state.connect_gen += 1;
                    let connect_gen = state.connect_gen;
                    let tx_fin = tx.clone();
                    let ssid = net.ssid.clone();
                    state.connect_in_flight = true;
                    state.connecting_ssid = Some(ssid.clone());
                    state.sync_active_network();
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
                        let _ = tx_fin.try_send(NetworkMsg::ConnectFinished {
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
                if let Some(ref mut auth) = state.auth_state {
                    auth.identity = text;
                    auth.error_msg = None;
                }
            }
            NetworkMsg::PasswordInput(text) => {
                if let Some(ref mut auth) = state.auth_state {
                    auth.password = text;
                    auth.error_msg = None;
                }
            }
            NetworkMsg::ToggleNoCaCert => {
                if let Some(ref mut auth) = state.auth_state {
                    auth.no_ca_cert = !auth.no_ca_cert;
                }
            }
            NetworkMsg::SubmitAuth(ssid) => {
                if state.is_connecting_in_flight() {
                    return;
                }
                let Some(ref mut auth) = state.auth_state else {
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
                state.action_error = None;
                state.connect_gen += 1;
                let connect_gen = state.connect_gen;
                state.connect_in_flight = true;
                state.connecting_ssid = Some(ssid.clone());
                state.needs_list_rebuild.set(true);

                let is_ent = auth.is_enterprise;
                let security = auth.security.clone();
                let identity = auth.identity.clone();
                let pass = auth.password.clone();
                let no_ca = auth.no_ca_cert;
                let tx_fin = tx.clone();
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
                    let _ = tx_fin.try_send(NetworkMsg::ConnectFinished {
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
                if generation != state.connect_gen {
                    return;
                }
                state.connect_in_flight = false;
                if !state.wifi_enabled {
                    state.sync_modal_lock(false);
                    return;
                }
                state.saved_connections = saved;
                state.active_ssid = active_ssid;
                state.active_details = active_details;
                state.hotspot_active = hotspot_active;
                state.connectivity = connectivity;
                state.networks = networks;
                state.connecting_ssid = None;
                state.sync_active_network();
                hw::notify_network_changed();
                if success {
                    state.expanded_ssid = if connectivity == hw::NetworkConnectivity::Portal {
                        Some(ssid)
                    } else {
                        None
                    };
                    state.auth_state = None;
                } else {
                    let err_text = error.unwrap_or_else(|| {
                        tr("Connection error", "Ошибка подключения").to_string()
                    });
                    let clean = err_text
                        .trim_start_matches("Error: ")
                        .trim_start_matches("Ошибка: ");
                    state.expanded_ssid = Some(ssid.clone());
                    update_auth_state_on_failure(&mut state.auth_state, &ssid, &state.networks, clean);
                }
                state.needs_list_rebuild.set(true);
                let modal_active = state
                    .auth_state
                    .as_ref()
                    .is_some_and(|a| !state.saved_connections.contains_key(&a.ssid));
                state.sync_modal_lock(modal_active);
            }
            NetworkMsg::DisconnectFinished {
                generation,
                networks,
                saved,
                active_ssid,
                hotspot_active,
                connectivity,
            } => {
                if generation != state.connect_gen {
                    return;
                }
                state.is_disconnecting = false;
                if !state.wifi_enabled {
                    return;
                }
                state.saved_connections = saved;
                state.active_ssid = active_ssid;
                state.active_details = None;
                state.hotspot_active = hotspot_active;
                state.connectivity = connectivity;
                state.networks = networks;
                state.connecting_ssid = None;
                state.sync_active_network();
                hw::notify_network_changed();
            }
            NetworkMsg::StopHotspot => {
                state.scan_gen += 1;
                let scan_gen = state.scan_gen;
                let tx_fin = tx.clone();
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
                    let _ = tx_fin.try_send(NetworkMsg::RescanFinished {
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
                state.sync_modal_lock(false);
                (state.nav_cb)("control");
            }
    }
}

impl Drop for NetworkState {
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
    let (tx, rx) = async_channel::unbounded::<NetworkMsg>();
    let has_wifi = hw::network::has_wifi_device();
    let syncing_switch = Rc::new(Cell::new(false));
    let init_scan_gen = 1u64;

    let root = gtk4::Box::new(Orientation::Vertical, 10);
    root.add_css_class("popup-container");
    root.set_size_request(390, 420);

    // Header (Back, Title, Power switch)
    let header_box = gtk4::Box::new(Orientation::Horizontal, 8);
    header_box.set_valign(Align::Center);

    let back_btn = gtk4::Button::with_label(tr("‹ Back", "‹ Назад"));
    back_btn.add_css_class("back-btn");
    back_btn.set_valign(Align::Center);
    {
        let tx_back = tx.clone();
        back_btn.connect_clicked(move |_| {
            let _ = tx_back.try_send(NetworkMsg::Back);
        });
    }
    header_box.append(&back_btn);

    let title_lbl = gtk4::Label::new(Some(tr("Wi-Fi & Networks", "Wi-Fi и сети")));
    title_lbl.add_css_class("cc-host");
    title_lbl.set_hexpand(true);
    title_lbl.set_xalign(0.0);
    title_lbl.set_valign(Align::Center);
    header_box.append(&title_lbl);

    let pwr_switch = gtk4::Switch::new();
    pwr_switch.set_active(has_wifi);
    pwr_switch.set_valign(Align::Center);
    {
        let tx_sw = tx.clone();
        let syncing_sw = Rc::clone(&syncing_switch);
        pwr_switch.connect_state_set(move |_, active| {
            if !syncing_sw.get() {
                let _ = tx_sw.try_send(NetworkMsg::ToggleWifi(active));
            }
            glib::Propagation::Proceed
        });
    }
    header_box.append(&pwr_switch);
    root.append(&header_box);

    // Subheader (AVAILABLE NETWORKS / HOTSPOT, Rescan button)
    let subhead_box = gtk4::Box::new(Orientation::Horizontal, 8);

    let subhead_lbl = gtk4::Label::new(Some(tr("AVAILABLE NETWORKS", "ДОСТУПНЫЕ СЕТИ")));
    subhead_lbl.add_css_class("cc-label");
    subhead_lbl.set_xalign(0.0);
    subhead_lbl.set_hexpand(true);
    subhead_box.append(&subhead_lbl);

    let rescan_btn = gtk4::Button::new();
    rescan_btn.add_css_class("cc-chip");
    {
        let tx_rescan = tx.clone();
        rescan_btn.connect_clicked(move |_| {
            let _ = tx_rescan.try_send(NetworkMsg::StartRescan);
        });
    }
    subhead_box.append(&rescan_btn);
    root.append(&subhead_box);

    // Scrolled Network List
    let scroll_win = gtk4::ScrolledWindow::new();
    scroll_win.add_css_class("list-scroll");
    scroll_win.set_policy(PolicyType::Never, PolicyType::External);
    scroll_win.set_overlay_scrolling(false);
    scroll_win.set_propagate_natural_height(false);
    scroll_win.set_min_content_height(300);
    scroll_win.set_max_content_height(300);
    scroll_win.set_vexpand(true);

    let list_box = gtk4::Box::new(Orientation::Vertical, 4);
    scroll_win.set_child(Some(&list_box));
    root.append(&scroll_win);

    // Initial background scan
    {
        let tx_init = tx.clone();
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
            let _ = tx_init.try_send(NetworkMsg::InitialScanLoaded {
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
    }

    let mut state = NetworkState {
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
        poll_in_flight: Arc::new(AtomicBool::new(false)),
        syncing_switch,
        needs_list_rebuild: Cell::new(false),
        nav_cb: std::boxed::Box::new(nav_cb),
        close_cb: std::boxed::Box::new(close_cb),
    };

    let widgets = ViewWidgets {
        pwr_switch,
        subhead_lbl,
        rescan_btn,
        scroll_win,
        list_box,
    };

    sync_header_ui(&widgets, &state);
    let _ = populate_wifi_list(
        &widgets.list_box,
        &state.networks,
        &state.saved_connections,
        state.active_details.as_ref(),
        state.connectivity,
        state.expanded_ssid.as_deref(),
        state.auth_state.as_ref(),
        state.action_error.as_deref(),
        state.hotspot_active,
        state.wifi_enabled,
        state.is_scanning,
        &tx,
    );

    // Event loop
    {
        let tx_loop = tx.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                handle_network_msg(&mut state, msg, &tx_loop);
                sync_header_ui(&widgets, &state);
                flush_list_rebuild(&widgets, &state, &tx_loop);
            }
        });
    }

    // PollStatus timer (1000 ms) on map/unmap/destroy
    let timer_id: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let timer_map = Rc::clone(&timer_id);
        let tx_poll = tx.clone();
        let root_weak = root.downgrade();
        root.connect_map(move |_| {
            if timer_map.borrow().is_none() {
                let timer_cb = Rc::clone(&timer_map);
                let tx_t = tx_poll.clone();
                let r_weak = root_weak.clone();
                let id = glib::timeout_add_local(Duration::from_millis(1000), move || {
                    if r_weak.upgrade().is_none() {
                        timer_cb.borrow_mut().take();
                        return glib::ControlFlow::Break;
                    }
                    if let Err(async_channel::TrySendError::Closed(_)) =
                        tx_t.try_send(NetworkMsg::PollStatus)
                    {
                        timer_cb.borrow_mut().take();
                        return glib::ControlFlow::Break;
                    }
                    glib::ControlFlow::Continue
                });
                *timer_map.borrow_mut() = Some(id);
            }
        });
    }
    {
        let timer_unmap = Rc::clone(&timer_id);
        root.connect_unmap(move |_| {
            if let Some(id) = timer_unmap.borrow_mut().take() {
                id.remove();
            }
        });
    }
    {
        let timer_destroy = Rc::clone(&timer_id);
        root.connect_destroy(move |_| {
            if let Some(id) = timer_destroy.borrow_mut().take() {
                id.remove();
            }
            tx.close();
        });
    }

    (root, 390, 420, Box::new(()))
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
