#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::collections::HashMap;

use crate::hw;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiAp {
    pub ssid: String,
    pub signal: u32,
    pub security: String,
    pub is_active: bool,
    pub is_connecting: bool,
    pub is_saved: bool,
}

#[derive(Clone, Debug)]
pub struct SavedConn {
    pub uuid: String,
    pub _name: String,
    pub autoconnect: bool,
}

pub fn query_saved_wifi_connections() -> HashMap<String, SavedConn> {
    let mut saved = HashMap::new();
    if let Ok(out) = hw::network::run_nmcli(3, &["-t", "-f", "UUID,TYPE,AUTOCONNECT,NAME", "connection", "show"])
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let parts = hw::split_nmcli_escaped(line);
            let mut it = parts.into_iter();
            if let (Some(p0), Some(p1), Some(p2), Some(p3)) =
                (it.next(), it.next(), it.next(), it.next())
            {
                let uuid = p0.trim().to_string();
                let ctype = p1.trim();
                let autoconnect = p2.trim().eq_ignore_ascii_case("yes");
                let name = p3.trim().to_string();
                if !uuid.is_empty() && (ctype == "802-11-wireless" || ctype == "wifi") {
                    let (is_ap, real_ssid) = hw::network::get_wifi_connection_meta(&uuid);
                    if is_ap {
                        continue;
                    }
                    let ssid = real_ssid.unwrap_or_else(|| name.clone());
                    if !ssid.is_empty() {
                        let conn = SavedConn {
                            uuid,
                            _name: name,
                            autoconnect,
                        };
                        saved.insert(ssid, conn);
                    }
                }
            }
        }
    }
    saved
}

pub fn query_wifi_networks_with_state(
    rescan: bool,
    hotspot_active: bool,
    active_ssid: Option<&str>,
    saved_map: &HashMap<String, SavedConn>,
) -> Vec<WifiAp> {
    if hotspot_active {
        return Vec::new();
    }
    let mut networks: Vec<WifiAp> = Vec::new();

    let rescan_arg = if rescan { "yes" } else { "no" };
    if let Ok(out) = hw::network::run_nmcli(
        10,
        &[
            "-t",
            "-f",
            "IN-USE,SSID,SIGNAL,SECURITY",
            "dev",
            "wifi",
            "list",
            "--rescan",
            rescan_arg,
        ],
    ) && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);

        for line in text.lines() {
            let parts = hw::split_nmcli_escaped(line);
            let mut it = parts.into_iter();
            if let (Some(in_use_raw), Some(ssid), Some(signal_raw), Some(security)) =
                (it.next(), it.next(), it.next(), it.next())
            {
                let _in_use = in_use_raw == "*";
                if ssid.trim().is_empty() {
                    continue;
                }
                let signal: u32 = signal_raw.parse().unwrap_or(50);
                let is_saved = saved_map.contains_key(&ssid);
                let is_active = active_ssid == Some(ssid.as_str());

                if let Some(existing) = networks.iter_mut().find(|n| n.ssid == ssid) {
                    existing.signal = existing.signal.max(signal);
                    existing.is_active = is_active;
                } else {
                    networks.push(WifiAp {
                        ssid,
                        signal,
                        security,
                        is_active,
                        is_connecting: false,
                        is_saved,
                    });
                }
            }
        }
    }

    if let Some(act) = active_ssid {
        if let Some(existing) = networks.iter_mut().find(|n| n.ssid == act) {
            existing.is_active = true;
        } else {
            networks.push(WifiAp {
                ssid: act.to_string(),
                signal: 100,
                security: String::new(),
                is_active: true,
                is_connecting: false,
                is_saved: saved_map.contains_key(act),
            });
        }
    }

    networks.sort_by(|a, b| {
        b.is_active
            .cmp(&a.is_active)
            .then_with(|| b.is_saved.cmp(&a.is_saved))
            .then_with(|| b.signal.cmp(&a.signal))
    });

    networks
}

#[allow(dead_code)]
pub fn query_wifi_networks(rescan: bool) -> Vec<WifiAp> {
    if hw::is_hotspot_active() {
        return Vec::new();
    }
    let saved_map = query_saved_wifi_connections();
    let active_ssid = hw::get_active_wifi_ssid();
    query_wifi_networks_with_state(rescan, false, active_ssid.as_deref(), &saved_map)
}

pub fn parse_cmd_output(res: Result<std::process::Output, std::io::Error>) -> (bool, String) {
    match res {
        Ok(r) => {
            if r.status.success() {
                (true, String::new())
            } else {
                let err = hw::network::clean_nmcli_error(&String::from_utf8_lossy(&r.stderr));
                let msg = if err.is_empty() {
                    hw::network::clean_nmcli_error(&String::from_utf8_lossy(&r.stdout))
                } else {
                    err
                };
                (false, msg)
            }
        }
        Err(e) => (false, e.to_string()),
    }
}
