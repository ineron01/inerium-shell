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
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use gtk4::prelude::*;
use gtk4::{Align, Button, GestureClick, Label, Orientation};
use inerium_i18n::{tr, tr_fmt, tr_plural};
use inerium_tools::desktop::control_center::DEFAULT_HEADER_ORDER;

use super::{ControlCenterMsg, ControlCenterState};
use crate::hw;

static THEME_TOGGLE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct FlagGuard(&'static AtomicBool);

impl Drop for FlagGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub struct HeaderWidgets {
    pub root: gtk4::Box,
    pub right_box: gtk4::Box,
    pub battery_lbl: Label,
    pub uptime_lbl: Label,
    pub upd_btn: Button,
    pub upd_lbl: Label,
    pub quick_share_btn: Button,
    pub settings_btn: Button,
    pub idle_btn: Button,
    pub lock_btn: Button,
    pub power_btn: Button,
    pub last_header_order: RefCell<Vec<String>>,
}

pub fn get_theme_info() -> (bool, String, String) {
    let home = hw::home_dir();

    let cur_json = home.join(".config/inerium/current.json");
    if let Ok(content) = std::fs::read_to_string(&cur_json)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
    {
        let variant = val
            .get("variant")
            .and_then(|v| v.as_str())
            .unwrap_or("dark");
        let name = val
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("Kanagawa Dragon");
        let author = val
            .get("author")
            .and_then(|v| v.as_str())
            .unwrap_or("rebelot");
        return (variant == "dark", name.to_string(), author.to_string());
    }
    let is_dark = crate::theme::detect_theme() == crate::theme::ThemeMode::Dark;
    if is_dark {
        (true, "Kanagawa Dragon".to_string(), "rebelot".to_string())
    } else {
        (false, "Inerium Light".to_string(), "Inerium Core".to_string())
    }
}

pub fn build_header(
    state: &ControlCenterState,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> HeaderWidgets {
    let root = gtk4::Box::new(Orientation::Horizontal, 8);
    root.add_css_class("cc-head");
    root.set_valign(Align::Center);

    let left_box = gtk4::Box::new(Orientation::Vertical, 2);
    left_box.set_hexpand(true);
    left_box.set_valign(Align::Center);

    let host_lbl = Label::new(Some(&state.hostname));
    host_lbl.add_css_class("cc-host");
    host_lbl.set_xalign(0.0);
    left_box.append(&host_lbl);

    let meta_row = gtk4::Box::new(Orientation::Horizontal, 8);
    meta_row.set_valign(Align::Center);

    let battery_lbl = Label::new(None);
    battery_lbl.add_css_class("cc-meta-accent");
    battery_lbl.set_xalign(0.0);
    meta_row.append(&battery_lbl);

    let uptime_lbl = Label::new(None);
    uptime_lbl.add_css_class("cc-meta");
    uptime_lbl.set_xalign(0.0);
    meta_row.append(&uptime_lbl);

    let upd_btn = Button::new();
    upd_btn.add_css_class("cc-meta-btn");
    upd_btn.set_valign(Align::Center);

    let upd_lbl = Label::new(None);
    upd_lbl.add_css_class("cc-meta-btn-lbl");
    upd_lbl.set_xalign(0.0);
    upd_btn.set_child(Some(&upd_lbl));

    {
        let tx_upd = tx.clone();
        let click_gesture = GestureClick::new();
        click_gesture.set_button(0);
        click_gesture.connect_pressed(move |gesture, _, _, _| {
            let btn = gesture.current_button();
            if btn == 1 {
                let _ = tx_upd.try_send(ControlCenterMsg::LaunchUpdateTerminal);
            } else if btn == 3 {
                let _ = tx_upd.try_send(ControlCenterMsg::CheckUpdates);
            }
        });
        upd_btn.add_controller(click_gesture);
    }

    meta_row.append(&upd_btn);
    left_box.append(&meta_row);
    root.append(&left_box);

    // Right icon buttons
    let right_box = gtk4::Box::new(Orientation::Horizontal, 6);
    right_box.set_valign(Align::Center);

    let quick_share_btn = Button::with_label("󰕓");
    quick_share_btn.add_css_class("cc-icon-btn");
    quick_share_btn.set_valign(Align::Center);
    quick_share_btn.set_tooltip_text(Some(tr("Quick Share", "Quick Share")));
    quick_share_btn.set_visible(false);
    {
        let tx_qs = tx.clone();
        quick_share_btn.connect_clicked(move |_| {
            let _ = tx_qs.try_send(ControlCenterMsg::OpenQuickShare);
        });
    }
    right_box.append(&quick_share_btn);

    let settings_btn = Button::with_label("󰒓");
    settings_btn.add_css_class("cc-icon-btn");
    settings_btn.set_valign(Align::Center);
    {
        let tx_set = tx.clone();
        settings_btn.connect_clicked(move |_| {
            let _ = tx_set.try_send(ControlCenterMsg::OpenSettings);
        });
    }
    {
        let tx_theme = tx.clone();
        let rmb_gesture = GestureClick::new();
        rmb_gesture.set_button(3);
        rmb_gesture.connect_pressed(move |_, _, _, _| {
            let _ = tx_theme.try_send(ControlCenterMsg::ToggleTheme);
        });
        settings_btn.add_controller(rmb_gesture);
    }
    right_box.append(&settings_btn);

    let idle_btn = Button::new();
    idle_btn.add_css_class("cc-icon-btn");
    idle_btn.set_valign(Align::Center);
    {
        let tx_idle = tx.clone();
        idle_btn.connect_clicked(move |_| {
            let _ = tx_idle.try_send(ControlCenterMsg::ToggleHypridle);
        });
    }
    right_box.append(&idle_btn);

    let lock_btn = Button::with_label("󰌾");
    lock_btn.add_css_class("cc-icon-btn");
    lock_btn.set_valign(Align::Center);
    lock_btn.set_tooltip_text(Some(tr("Lock", "Заблокировать")));
    {
        let tx_lock = tx.clone();
        lock_btn.connect_clicked(move |_| {
            let _ = tx_lock.try_send(ControlCenterMsg::LockScreen);
        });
    }
    right_box.append(&lock_btn);

    let power_btn = Button::with_label("⏻");
    power_btn.add_css_class("cc-icon-btn");
    power_btn.add_css_class("danger");
    power_btn.set_valign(Align::Center);
    power_btn.set_tooltip_text(Some(tr("Power menu", "Меню питания")));
    {
        let tx_pow = tx.clone();
        power_btn.connect_clicked(move |_| {
            let _ = tx_pow.try_send(ControlCenterMsg::PowerMenu);
        });
    }
    right_box.append(&power_btn);

    root.append(&right_box);

    let widgets = HeaderWidgets {
        root,
        right_box,
        battery_lbl,
        uptime_lbl,
        upd_btn,
        upd_lbl,
        quick_share_btn,
        settings_btn,
        idle_btn,
        lock_btn,
        power_btn,
        last_header_order: RefCell::new(Vec::new()),
    };
    sync_header(&widgets, state);
    widgets
}

fn sync_header_button_order(widgets: &HeaderWidgets, header_order: &[String]) {
    let target_order: Vec<String> = if header_order.is_empty() {
        DEFAULT_HEADER_ORDER
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    } else {
        header_order.to_vec()
    };

    if *widgets.last_header_order.borrow() == target_order {
        return;
    }

    while let Some(child) = widgets.right_box.first_child() {
        widgets.right_box.remove(&child);
    }

    for id in &target_order {
        match id.as_str() {
            "quick_share" => widgets.right_box.append(&widgets.quick_share_btn),
            "settings" => widgets.right_box.append(&widgets.settings_btn),
            "autolock" => widgets.right_box.append(&widgets.idle_btn),
            "lock" => widgets.right_box.append(&widgets.lock_btn),
            "power" => widgets.right_box.append(&widgets.power_btn),
            _ => {}
        }
    }

    *widgets.last_header_order.borrow_mut() = target_order;
}

pub fn sync_header(widgets: &HeaderWidgets, state: &ControlCenterState) {
    sync_header_button_order(widgets, &state.cfg.header_order);
    widgets.battery_lbl.set_label(&state.battery_line);
    widgets.uptime_lbl.set_label(&state.uptime_line);

    widgets
        .upd_btn
        .set_visible(state.has_updates_tool && state.cfg.show_updates);
    widgets.upd_btn.set_css_classes(if state.updates.total > 0 {
        &["cc-meta-btn", "has-updates"]
    } else {
        &["cc-meta-btn"]
    });

    let upd_tooltip = if state.updates.total > 0 {
        let pkg_word = tr_plural(
            state.updates.total,
            "package",
            "packages",
            "пакет",
            "пакета",
            "пакетов",
        );
        let mut tt = tr_fmt!(
            "Ready to update: {total} {pkg_word}\n• Repositories: {repo}\n• AUR: {aur}",
            "Готово к обновлению: {total} {pkg_word}\n• Репозитории: {repo}\n• AUR: {aur}",
            total = state.updates.total,
            pkg_word = pkg_word,
            repo = state.updates.repo,
            aur = state.updates.aur,
        );
        if !state.updates.sample_packages.is_empty() {
            tt.push_str(tr("\n\nPackages:\n  ", "\n\nПакеты:\n  "));
            tt.push_str(&state.updates.sample_packages.join(", "));
        }
        tt.push_str(&tr_fmt!(
            "\n\nLMB: Update system ({helper})\nRMB: Recheck",
            "\n\nЛКМ: Обновить систему ({helper})\nПКМ: Перепроверить",
            helper = state.upgrade_helper_name,
        ));
        tt
    } else {
        tr_fmt!(
            "All packages up to date\nLMB: Update ({helper})\nRMB: Recheck",
            "Все пакеты обновлены\nЛКМ: Обновить ({helper})\nПКМ: Перепроверить",
            helper = state.upgrade_helper_name,
        )
    };
    widgets.upd_btn.set_tooltip_text(Some(&upd_tooltip));
    widgets.upd_lbl.set_label(&if state.is_updating_check {
        "󰑐 ...".to_string()
    } else {
        format!("󰚰  {}", state.updates.total)
    });

    widgets
        .quick_share_btn
        .set_visible(state.cfg.show_quick_share && state.quick_share_available);

    widgets.settings_btn.set_visible(state.cfg.show_settings);
    widgets.settings_btn.set_tooltip_text(Some(&format!(
        "{}: {} — {}",
        tr("Settings", "Настройки"),
        state.theme_name,
        tr(
            "LMB: open Inerium Settings, RMB: toggle theme",
            "ЛКМ: открыть Inerium Settings, ПКМ: переключить тему"
        )
    )));

    widgets.idle_btn.set_visible(state.cfg.show_autolock);
    widgets.idle_btn.set_css_classes(if state.is_idle_active {
        &["cc-icon-btn"]
    } else {
        &["cc-icon-btn", "amber", "on"]
    });
    widgets
        .idle_btn
        .set_label(if state.is_idle_active { "󰒳" } else { "󰈈" });
    widgets
        .idle_btn
        .set_tooltip_text(Some(if state.is_idle_active {
            tr("Autolock: On", "Автоблокировка: вкл")
        } else {
            tr("Autolock: Off", "Автоблокировка: выкл")
        }));

    widgets.lock_btn.set_visible(state.cfg.show_lock);
    widgets.power_btn.set_visible(state.cfg.show_power);
}

pub fn handle_header_msg(
    state: &mut ControlCenterState,
    msg: &ControlCenterMsg,
    tx: &async_channel::Sender<ControlCenterMsg>,
) -> bool {
    match msg {
        ControlCenterMsg::CheckUpdates => {
            if state.is_updating_check {
                return true;
            }
            state.is_updating_check = true;
            let s = tx.clone();
            thread::spawn(move || {
                let _ = inerium_tools::tools::updates::perform_check();
                let fresh = hw::get_updates_info();
                let _ = s.send_blocking(ControlCenterMsg::UpdatesChecked(fresh));
            });
            true
        }
        ControlCenterMsg::UpdatesChecked(fresh) => {
            state.is_updating_check = false;
            state.updates = fresh.clone();
            true
        }
        ControlCenterMsg::LaunchUpdateTerminal => {
            (state.close_cb)();
            let Some(helper) = inerium_tools::tools::updates::detect_upgrade_helper() else {
                return true;
            };
            let Some(term) = inerium_tools::desktop::resolve_terminal() else {
                return true;
            };
            let err_prompt = tr_fmt!(
                "\\n[{helper} exited with code %s] Press Enter to close...",
                "\\n[{helper} завершился с кодом %s] Нажмите Enter для закрытия...",
                helper = helper.label(),
            );
            let cmd = format!(
                "{}; rc=$?; inerium-updates --check >/dev/null 2>&1 || true; if [ \"$rc\" -ne 0 ]; then printf '{err_prompt}' \"$rc\"; read -r _; fi",
                helper.shell_cmd()
            );
            let term_args = inerium_tools::desktop::build_terminal_args(
                &term,
                Some("Inerium Update"),
                &["sh", "-c", &cmd],
            );
            thread::spawn(move || {
                let child = Command::new("uwsm")
                    .args(["app", "--", &term])
                    .args(&term_args)
                    .spawn()
                    .or_else(|_| Command::new(&term).args(&term_args).spawn());
                if let Ok(mut c) = child {
                    let _ = c.wait();
                }
            });
            true
        }
        ControlCenterMsg::ToggleHypridle => {
            state.is_idle_active = !state.is_idle_active;
            super::update_cached_idle_active(state.is_idle_active);
            hw::toggle_hypridle(state.is_idle_active);
            true
        }
        ControlCenterMsg::ToggleTheme => {
            if THEME_TOGGLE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                return true;
            }
            state.is_dark_theme = !state.is_dark_theme;
            let s = tx.clone();
            thread::spawn(move || {
                let _guard = FlagGuard(&THEME_TOGGLE_IN_FLIGHT);
                let _ = inerium_theme::toggle_theme();
                let (is_dark, name, author) = get_theme_info();
                let _ = s.send_blocking(ControlCenterMsg::ThemeUpdated {
                    is_dark,
                    name,
                    author,
                });
            });
            true
        }
        ControlCenterMsg::ThemeUpdated {
            is_dark,
            name,
            author,
        } => {
            state.is_dark_theme = *is_dark;
            state.theme_name = name.clone();
            state.theme_author = author.clone();
            true
        }
        ControlCenterMsg::OpenQuickShare => {
            (state.close_cb)();
            thread::spawn(|| {
                let _ = inerium_tools::desktop::launch_quick_share(&[]);
            });
            true
        }
        ControlCenterMsg::OpenSettings => {
            (state.close_cb)();
            crate::spawn_inerium_settings(None);
            true
        }
        ControlCenterMsg::LockScreen => {
            (state.close_cb)();
            thread::spawn(|| {
                let _ = Command::new("sh")
                    .args([
                        "-c",
                        "if systemctl --user is-active -q hypridle.service; then loginctl lock-session; else pidof hyprlock >/dev/null || hyprlock; fi",
                    ])
                    .output();
            });
            true
        }
        ControlCenterMsg::PowerMenu => {
            (state.nav_cb)("power");
            true
        }
        _ => false,
    }
}
