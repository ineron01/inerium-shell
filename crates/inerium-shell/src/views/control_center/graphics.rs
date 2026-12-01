use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use inerium_i18n::{tr, tr_fmt};
use relm4::ComponentSender;

use super::{ControlCenterModel, ControlCenterMsg};
use crate::hw;

pub(super) static GPU_SWITCH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

pub fn handle_graphics_msg(
    model: &mut ControlCenterModel,
    msg: &ControlCenterMsg,
    sender: &ComponentSender<ControlCenterModel>,
) -> bool {
    match msg {
        ControlCenterMsg::SwitchGpuMode(target) => {
            if model.gpu_mode == *target || GPU_SWITCH_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                return true;
            }
            model.gpu_switching = true;
            model.gpu_status_ok = false;
            model.gpu_status_text = tr_fmt!(
                "󰑐 Switching to {}: rebuilding initramfs...",
                "󰑐 Переключение на {}: пересборка initramfs...",
                target
            );
            crate::set_modal_dialog_active(true);
            let s = sender.clone();
            let tgt = *target;
            thread::spawn(move || {
                let ok = hw::switch_gpu_mode(tgt);
                GPU_SWITCH_IN_FLIGHT.store(false, Ordering::Release);
                gtk4::glib::idle_add_once(|| {
                    crate::set_modal_dialog_active(false);
                });
                if ok {
                    super::update_last_cli_gpu_mode(tgt);
                }
                let _ = s.input_sender().send(ControlCenterMsg::GpuSwitchFinished(ok, tgt));
            });
            true
        }
        ControlCenterMsg::GpuSwitchFinished(ok, target) => {
            model.gpu_switching = false;
            if *ok {
                model.gpu_mode = target.to_string();
                super::update_last_cli_gpu_mode(target);
                model.gpu_status_ok = true;
                model.gpu_status_text = tr(
                    "󰄬 Ready. Mode will apply after reboot.",
                    "󰄬 Готово. Режим применится после перезагрузки.",
                )
                .to_string();
                model.show_reboot = true;
            } else {
                model.gpu_status_ok = false;
                model.gpu_status_text = tr(
                    "󰅙 Envycontrol switch error",
                    "󰅙 Ошибка переключения envycontrol",
                )
                .to_string();
            }
            true
        }
        ControlCenterMsg::Reboot => {
            if let Ok(mut child) = Command::new("systemctl").arg("reboot").spawn() {
                thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            true
        }
        _ => false,
    }
}
