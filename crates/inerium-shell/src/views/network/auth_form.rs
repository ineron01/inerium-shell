#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use gtk4::prelude::*;
use gtk4::{Button, CheckButton, Label, Orientation};
use inerium_i18n::tr;

use crate::hw;

use super::backend::WifiAp;
use super::NetworkMsg;

#[derive(Clone, Debug, Default)]
pub struct AuthFormState {
    pub ssid: String,
    pub security: String,
    pub identity: String,
    pub anonymous_identity: String,
    pub password: String,
    pub eap_method: hw::EapMethod,
    pub no_ca_cert: bool,
    pub is_enterprise: bool,
    pub show_form: bool,
    pub error_msg: Option<String>,
    pub is_connecting: bool,
}

pub fn is_auth_input_valid(is_enterprise: bool, identity: &str, password: &str) -> bool {
    if is_enterprise {
        !identity.trim().is_empty() && !password.is_empty()
    } else {
        password.len() >= 8
    }
}

pub fn build_auth_form(
    net: &WifiAp,
    auth_state: Option<&AuthFormState>,
    tx: &async_channel::Sender<NetworkMsg>,
) -> gtk4::Box {
    let drawer = gtk4::Box::new(Orientation::Vertical, 6);
    drawer.add_css_class("card-drawer-inner");
    drawer.set_hexpand(true);

    let scoped_auth = auth_state.filter(|a| a.ssid == net.ssid);
    let is_ent = net.security.contains("802.1X") || net.security.contains("EAP");
    let cur_identity = scoped_auth.map(|a| a.identity.as_str()).unwrap_or("");
    let cur_anon = scoped_auth
        .map(|a| a.anonymous_identity.as_str())
        .unwrap_or("");
    let cur_pass = scoped_auth.map(|a| a.password.as_str()).unwrap_or("");
    let cur_eap = scoped_auth.map(|a| a.eap_method).unwrap_or_default();
    let cur_no_ca = scoped_auth.map(|a| a.no_ca_cert).unwrap_or(true);
    let cur_err = scoped_auth.and_then(|a| a.error_msg.as_deref());
    let is_connecting = scoped_auth.map(|a| a.is_connecting).unwrap_or(false);

    // Construct Connect Button first so text entry listeners can update its sensitivity
    let is_valid_init = is_auth_input_valid(is_ent, cur_identity, cur_pass);
    let conn_btn = Button::new();
    conn_btn.add_css_class("drawer-chip");
    conn_btn.add_css_class("on");
    conn_btn.set_hexpand(true);
    if is_connecting {
        conn_btn.set_sensitive(false);
        conn_btn.set_label(tr("󰑐 Connecting...", "󰑐 Подключение..."));
    } else {
        conn_btn.set_sensitive(is_valid_init);
        conn_btn.set_label(tr("󰄬 Connect", "󰄬 Подключить"));
    }
    let tx_sub = tx.clone();
    let ssid_sub = net.ssid.clone();
    conn_btn.connect_clicked(move |_| {
        let _ = tx_sub.try_send(NetworkMsg::SubmitAuth(ssid_sub.clone()));
    });

    // 1. Enterprise EAP method, Identity & Anonymous Identity
    let (id_entry_opt, anon_entry_opt) = if is_ent {
        let eap_drop =
            gtk4::DropDown::from_strings(&["PEAP / MSCHAPv2", "TTLS / PAP", "TTLS / MSCHAPv2"]);
        eap_drop.add_css_class("drawer-entry");
        eap_drop.set_hexpand(true);
        eap_drop.set_sensitive(!is_connecting);
        let init_idx = match cur_eap {
            hw::EapMethod::PeapMschapv2 => 0,
            hw::EapMethod::TtlsPap => 1,
            hw::EapMethod::TtlsMschapv2 => 2,
        };
        eap_drop.set_selected(init_idx);
        let tx_eap = tx.clone();
        eap_drop.connect_selected_notify(move |dd| {
            let method = match dd.selected() {
                1 => hw::EapMethod::TtlsPap,
                2 => hw::EapMethod::TtlsMschapv2,
                _ => hw::EapMethod::PeapMschapv2,
            };
            let _ = tx_eap.try_send(NetworkMsg::SelectEapMethod(method));
        });
        drawer.append(&eap_drop);

        let id_entry = gtk4::Entry::new();
        id_entry.add_css_class("drawer-entry");
        id_entry.set_placeholder_text(Some(tr("Username / Student ID", "Логин / ID студента")));
        id_entry.set_text(cur_identity);
        id_entry.set_sensitive(!is_connecting);
        drawer.append(&id_entry);

        let anon_entry = gtk4::Entry::new();
        anon_entry.add_css_class("drawer-entry");
        anon_entry.set_placeholder_text(Some(tr(
            "Anonymous identity (optional)",
            "Анонимный логин (необязательно)",
        )));
        anon_entry.set_text(cur_anon);
        anon_entry.set_sensitive(!is_connecting);
        drawer.append(&anon_entry);

        (Some(id_entry), Some(anon_entry))
    } else {
        (None, None)
    };

    // 2. Password field (Personal & Enterprise)
    let pass_entry = gtk4::PasswordEntry::new();
    pass_entry.add_css_class("drawer-entry");
    pass_entry.set_placeholder_text(Some(tr("Password", "Пароль сети")));
    pass_entry.set_show_peek_icon(true);
    pass_entry.set_text(cur_pass);
    pass_entry.set_sensitive(!is_connecting);
    drawer.append(&pass_entry);

    // Auto-focus input field and scroll it into view smoothly
    if !is_connecting {
        let focus_target: gtk4::Widget = if let Some(ref id) = id_entry_opt {
            id.clone().upcast()
        } else {
            pass_entry.clone().upcast()
        };
        let target_weak = focus_target.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(target) = target_weak.upgrade() {
                target.grab_focus();
            }
        });
    }

    // Real-time sensitivity updater on keystroke
    let b_conn = conn_btn.clone();
    let p_entry_clone = pass_entry.clone();
    let id_entry_clone = id_entry_opt.clone();
    let check_valid = move || {
        if is_connecting {
            return false;
        }
        let p = p_entry_clone.text().to_string();
        let id = id_entry_clone
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default();
        is_auth_input_valid(is_ent, &id, &p)
    };

    let chk_p = check_valid.clone();
    let b_p = b_conn.clone();
    let tx_pass = tx.clone();
    pass_entry.connect_changed(move |e| {
        b_p.set_sensitive(chk_p());
        let _ = tx_pass.try_send(NetworkMsg::PasswordInput(e.text().to_string()));
    });

    let tx_act_pass = tx.clone();
    let ssid_act_pass = net.ssid.clone();
    pass_entry.connect_activate(move |_| {
        let _ = tx_act_pass.try_send(NetworkMsg::SubmitAuth(ssid_act_pass.clone()));
    });

    if let Some(ref id_entry) = id_entry_opt {
        let chk_id = check_valid;
        let b_id = b_conn;
        let tx_id = tx.clone();
        id_entry.connect_changed(move |e| {
            b_id.set_sensitive(chk_id());
            let _ = tx_id.try_send(NetworkMsg::IdentityInput(e.text().to_string()));
        });
        let tx_act_id = tx.clone();
        let ssid_act_id = net.ssid.clone();
        let p_for_id = pass_entry.clone();
        id_entry.connect_activate(move |_| {
            if p_for_id.text().is_empty() {
                p_for_id.grab_focus();
            } else {
                let _ = tx_act_id.try_send(NetworkMsg::SubmitAuth(ssid_act_id.clone()));
            }
        });
    }

    if let Some(ref anon_entry) = anon_entry_opt {
        let tx_anon = tx.clone();
        anon_entry.connect_changed(move |e| {
            let _ = tx_anon.try_send(NetworkMsg::AnonymousIdentityInput(e.text().to_string()));
        });
        let tx_act_anon = tx.clone();
        let ssid_act_anon = net.ssid.clone();
        let p_for_anon = pass_entry.clone();
        anon_entry.connect_activate(move |_| {
            if p_for_anon.text().is_empty() {
                p_for_anon.grab_focus();
            } else {
                let _ = tx_act_anon.try_send(NetworkMsg::SubmitAuth(ssid_act_anon.clone()));
            }
        });
    }

    // 3. CA bypass toggle (Enterprise only)
    if is_ent {
        let ca_check = CheckButton::with_label(tr(
            "Don't validate CA certificate",
            "Не проверять сертификат CA",
        ));
        ca_check.add_css_class("auth-ca-check");
        ca_check.set_active(cur_no_ca);
        ca_check.set_sensitive(!is_connecting);
        ca_check.set_tooltip_text(Some(tr(
            "Skip CA server certificate validation (recommended for university networks)",
            "Не проверять сертификат CA (рекомендуется для университетских сетей)",
        )));
        let tx_ca = tx.clone();
        ca_check.connect_toggled(move |_| {
            let _ = tx_ca.try_send(NetworkMsg::ToggleNoCaCert);
        });
        drawer.append(&ca_check);
    }

    // 4. Error label (if any)
    if let Some(err) = cur_err {
        let err_lbl = Label::new(Some(err));
        err_lbl.add_css_class("auth-error");
        err_lbl.set_xalign(0.0);
        err_lbl.set_wrap(true);
        drawer.append(&err_lbl);
    }

    // 5. Append Connect Button
    drawer.append(&conn_btn);

    drawer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_auth_input_validation_no_psk_trim() {
        // PSK with leading/trailing spaces of length 8 is valid (no trim)
        assert!(is_auth_input_valid(false, "", "        "));
        assert!(!is_auth_input_valid(false, "", "short7!"));
        assert!(is_auth_input_valid(false, "", "12345678"));

        // Enterprise requires non-empty trimmed identity and non-empty password
        assert!(!is_auth_input_valid(true, "   ", "pass"));
        assert!(!is_auth_input_valid(true, "user", ""));
        assert!(is_auth_input_valid(true, "user", " "));
    }
}
