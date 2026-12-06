use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use relm4::ComponentSender;

use super::{ControlCenterModel, ControlCenterMsg};
use crate::hw;

static THEME_TOGGLE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

pub fn get_theme_info() -> (bool, String, String) {
    let home = hw::home_dir();

    let cur_json = home.join(".config/inerium/current.json");
    if let Ok(content) = std::fs::read_to_string(&cur_json)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&content)
    {
        let variant = val.get("variant").and_then(|v| v.as_str()).unwrap_or("dark");
        let name = val.get("name").and_then(|v| v.as_str()).unwrap_or("Kanagawa Dragon");
        let author = val.get("author").and_then(|v| v.as_str()).unwrap_or("rebelot");
        return (variant == "dark", name.to_string(), author.to_string());
    }
    let is_dark = crate::theme::detect_theme() == crate::theme::ThemeMode::Dark;
    if is_dark {
        (true, "Kanagawa Dragon".to_string(), "rebelot".to_string())
    } else {
        (false, "Inerium Light".to_string(), "Inerium Core".to_string())
    }
}

pub fn handle_header_msg(
    model: &mut ControlCenterModel,
    msg: &ControlCenterMsg,
    sender: &ComponentSender<ControlCenterModel>,
) -> bool {
    match msg {
        ControlCenterMsg::CheckUpdates => {
            if model.is_updating_check {
                return true;
            }
            model.is_updating_check = true;
            let s = sender.clone();
            thread::spawn(move || {
                let _ = inerium_tools::tools::updates::perform_check();
                let fresh = hw::get_updates_info();
                let _ = s.input_sender().send(ControlCenterMsg::UpdatesChecked(fresh));
            });
            true
        }
        ControlCenterMsg::UpdatesChecked(fresh) => {
            model.is_updating_check = false;
            model.updates = fresh.clone();
            true
        }
        ControlCenterMsg::LaunchUpdateTerminal => {
            (model.close_cb)();
            let Some(helper) = inerium_tools::tools::updates::detect_upgrade_helper() else {
                return true;
            };
            let Some(term) = inerium_tools::desktop::resolve_terminal() else {
                return true;
            };
            let err_prompt = inerium_i18n::tr_fmt!(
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
            model.is_idle_active = !model.is_idle_active;
            super::update_cached_idle_active(model.is_idle_active);
            hw::toggle_hypridle(model.is_idle_active);
            true
        }
        ControlCenterMsg::ToggleTheme => {
            if THEME_TOGGLE_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                return true;
            }
            model.is_dark_theme = !model.is_dark_theme;
            let s = sender.clone();
            thread::spawn(move || {
                let _ = inerium_theme::toggle_theme();
                let (is_dark, name, author) = get_theme_info();
                THEME_TOGGLE_IN_FLIGHT.store(false, Ordering::Release);
                let _ = s.input_sender().send(ControlCenterMsg::ThemeUpdated {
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
            model.is_dark_theme = *is_dark;
            model.theme_name = name.clone();
            model.theme_author = author.clone();
            true
        }
        ControlCenterMsg::OpenSettings => {
            (model.close_cb)();
            crate::spawn_inerium_settings(None);
            true
        }
        ControlCenterMsg::LockScreen => {
            (model.close_cb)();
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
            (model.nav_cb)("power");
            true
        }
        _ => false,
    }
}
