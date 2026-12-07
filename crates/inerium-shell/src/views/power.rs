#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

use std::cell::Cell;
use std::process::Command;
use std::rc::Rc;
use std::thread;

use gdk4::Key;
use gtk4::prelude::*;
use gtk4::{Align, EventControllerKey, GestureClick, Orientation};
use inerium_i18n::tr;

#[derive(Clone, Copy, Debug)]
pub enum PowerAction {
    Lock,
    Logout,
    Suspend,
    Reboot,
    Poweroff,
    Cancel,
}

fn execute_power_action(action: PowerAction, acted: &Cell<bool>, close_cb: &dyn Fn()) {
    if acted.replace(true) {
        return;
    }
    close_cb();
    match action {
        PowerAction::Lock => {
            thread::spawn(|| {
                let _ = Command::new("sh")
                    .args([
                        "-c",
                        "if systemctl --user is-active -q hypridle.service; then loginctl lock-session; else pidof hyprlock >/dev/null || hyprlock; fi",
                    ])
                    .output();
            });
        }
        PowerAction::Logout => {
            thread::spawn(|| {
                let _ = Command::new("sh")
                    .args([
                        "-c",
                        "if uwsm check is-active >/dev/null 2>&1; then uwsm stop; else env -u HYPRLAND_INSTANCE_SIGNATURE hyprctl dispatch exit 2>/dev/null || hyprctl dispatch exit 2>/dev/null || loginctl terminate-session \"$XDG_SESSION_ID\"; fi",
                    ])
                    .output();
            });
        }
        PowerAction::Suspend => {
            thread::spawn(|| {
                let _ = Command::new("systemctl").arg("suspend").output();
            });
        }
        PowerAction::Reboot => {
            thread::spawn(|| {
                let _ = Command::new("systemctl").arg("reboot").output();
            });
        }
        PowerAction::Poweroff => {
            thread::spawn(|| {
                let _ = Command::new("systemctl").arg("poweroff").output();
            });
        }
        PowerAction::Cancel => {}
    }
}

fn build_power_card<FClose: Fn() + 'static>(
    icon: &str,
    label: &str,
    key_hint: &str,
    is_danger: bool,
    action: PowerAction,
    acted: Rc<Cell<bool>>,
    close_cb: Rc<FClose>,
) -> gtk4::Button {
    let btn = gtk4::Button::new();
    btn.add_css_class("power-card");
    if is_danger {
        btn.add_css_class("danger");
    }

    let inner = gtk4::Box::new(Orientation::Vertical, 6);
    inner.set_halign(Align::Center);
    inner.set_valign(Align::Center);

    let ico_lbl = gtk4::Label::new(Some(icon));
    ico_lbl.add_css_class("power-card-ico");

    let text_lbl = gtk4::Label::new(Some(label));
    text_lbl.add_css_class("power-card-label");

    let key_lbl = gtk4::Label::new(Some(key_hint));
    key_lbl.add_css_class("power-card-key");
    key_lbl.set_halign(Align::Center);
    key_lbl.set_valign(Align::Center);

    inner.append(&ico_lbl);
    inner.append(&text_lbl);
    inner.append(&key_lbl);
    btn.set_child(Some(&inner));

    btn.connect_clicked(move |_| {
        execute_power_action(action, &acted, &*close_cb);
    });

    btn
}

pub fn build_power_menu<FClose>(close_cb: FClose) -> (gtk4::Box, i32, i32, Box<dyn std::any::Any>)
where
    FClose: Fn() + 'static + Clone,
{
    let acted = Rc::new(Cell::new(false));
    let close_rc = Rc::new(close_cb);

    let root = gtk4::Box::new(Orientation::Vertical, 0);
    root.add_css_class("power-backdrop");
    root.set_hexpand(true);
    root.set_vexpand(true);
    root.set_halign(Align::Fill);
    root.set_valign(Align::Fill);

    let modal = gtk4::Box::new(Orientation::Vertical, 20);
    modal.add_css_class("power-modal");
    modal.set_size_request(840, -1);
    modal.set_hexpand(true);
    modal.set_vexpand(true);
    modal.set_halign(Align::Center);
    modal.set_valign(Align::Center);

    // Header
    let header = gtk4::Box::new(Orientation::Vertical, 4);
    header.set_halign(Align::Center);

    let title = gtk4::Label::new(Some(tr("Power Management", "Управление питанием")));
    title.add_css_class("power-title");
    title.set_halign(Align::Center);

    let subtitle = gtk4::Label::new(Some(tr(
        "Press 1–5 on keyboard or select an action",
        "Нажмите 1–5 на клавиатуре или выберите действие",
    )));
    subtitle.add_css_class("power-subtitle");
    subtitle.set_halign(Align::Center);

    header.append(&title);
    header.append(&subtitle);
    modal.append(&header);

    // Cards grid
    let grid = gtk4::Box::new(Orientation::Horizontal, 14);
    grid.set_homogeneous(true);

    let cards = [
        ("󰌾", tr("Lock", "Блокировка"), "1", false, PowerAction::Lock),
        ("󰍃", tr("Logout", "Выход"), "2", false, PowerAction::Logout),
        ("󰤄", tr("Suspend", "Сон"), "3", false, PowerAction::Suspend),
        ("󰜉", tr("Reboot", "Перезагрузка"), "4", false, PowerAction::Reboot),
        ("⏻", tr("Power Off", "Выключение"), "5", true, PowerAction::Poweroff),
    ];

    for (icon, label, key_hint, is_danger, action) in cards {
        let card = build_power_card(
            icon,
            label,
            key_hint,
            is_danger,
            action,
            Rc::clone(&acted),
            Rc::clone(&close_rc),
        );
        grid.append(&card);
    }
    modal.append(&grid);

    // Cancel button
    let cancel_btn = gtk4::Button::with_label(tr("Cancel (Esc)", "Отмена (Esc)"));
    cancel_btn.add_css_class("cc-chip");
    cancel_btn.add_css_class("power-cancel-btn");
    cancel_btn.set_halign(Align::Center);
    {
        let acted = Rc::clone(&acted);
        let close_rc = Rc::clone(&close_rc);
        cancel_btn.connect_clicked(move |_| {
            execute_power_action(PowerAction::Cancel, &acted, &*close_rc);
        });
    }
    modal.append(&cancel_btn);

    root.append(&modal);

    // Keyboard controller for keys 1..5 and Esc
    let key_ctrl = EventControllerKey::new();
    key_ctrl.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let acted = Rc::clone(&acted);
        let close_rc = Rc::clone(&close_rc);
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            let action = match key {
                Key::_1 | Key::KP_1 => Some(PowerAction::Lock),
                Key::_2 | Key::KP_2 => Some(PowerAction::Logout),
                Key::_3 | Key::KP_3 => Some(PowerAction::Suspend),
                Key::_4 | Key::KP_4 => Some(PowerAction::Reboot),
                Key::_5 | Key::KP_5 => Some(PowerAction::Poweroff),
                Key::Escape => Some(PowerAction::Cancel),
                _ => match key.to_unicode() {
                    Some('1') => Some(PowerAction::Lock),
                    Some('2') => Some(PowerAction::Logout),
                    Some('3') => Some(PowerAction::Suspend),
                    Some('4') => Some(PowerAction::Reboot),
                    Some('5') => Some(PowerAction::Poweroff),
                    _ => None,
                },
            };
            if let Some(act) = action {
                execute_power_action(act, &acted, &*close_rc);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    root.add_controller(key_ctrl);

    // Click outside modal
    let modal_weak = modal.downgrade();
    let click_gesture = GestureClick::new();
    click_gesture.connect_released(move |gesture, _, x, y| {
        if let Some(target) = gesture.widget()
            && let Some(m) = modal_weak.upgrade()
            && let Some(rect) = m.compute_bounds(&target)
        {
            let rx = rect.x() as f64;
            let ry = rect.y() as f64;
            let rw = rect.width() as f64;
            let rh = rect.height() as f64;
            if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
                return;
            }
        }
        execute_power_action(PowerAction::Cancel, &acted, &*close_rc);
    });
    root.add_controller(click_gesture);

    (root, 840, 320, Box::new(()))
}
